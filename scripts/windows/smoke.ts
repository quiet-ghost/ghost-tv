/**
 * Installs the Windows setup on a clean Windows (a CI runner), checks what it wrote and that the
 * installed programs run, upgrades over it, checks what it refuses, then uninstalls, silently and
 * through its dialogs, with and without the user's data (docs/releasing.md, "Windows").
 *
 * Usage: node scripts/windows/smoke.ts --setup <setup.exe> --zip <update zip> --pack <ghost-tv-pack.exe>
 *          [--version <X.Y.Z>] [--channel <channel>] [--standard-user] [--on-a-throwaway-machine]
 *
 * It installs into this account's real %LOCALAPPDATA%\Programs\ghost-tv and writes this account's
 * Start menu, uninstall entry and Credential Manager, so it runs only in CI (CI=true) or with
 * --on-a-throwaway-machine, and never where ghost-tv, its data or its sign-ins already are.
 * --standard-user: it must be running with a standard user's rights (as-standard-user.ts).
 */
import { spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, truncateSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { THROWAWAY, fail, powershell, requireThrowawayMachine, run, runCheck, step, summary } from "./run.ts";

const env = (name: string): string => process.env[name] ?? fail("smoke", `%${name}% isn't set`);

/** Every file under `dir`, relative with `/`, sorted. */
function files(dir: string, prefix = ""): string[] {
  return readdirSync(dir, { withFileTypes: true })
    .flatMap((e) => (e.isDirectory() ? files(join(dir, e.name), `${prefix}${e.name}/`) : [`${prefix}${e.name}`]))
    .toSorted();
}

/** What's in `a` and not in `b`. */
const missingFrom = (a: readonly string[], b: readonly string[]): string => a.filter((f) => !b.includes(f)).join(", ");
const sleep = (ms: number): Promise<void> => new Promise<void>((done) => setTimeout(() => done(), ms));
const machineKeys = (): string => ["HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall", "HKLM\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"].map((k) => run("reg.exe", ["query", k]).stdout).join("\n");
const machineFolders = (): string[] =>
  [env("ProgramFiles"), process.env["ProgramFiles(x86)"] ?? "", process.env["ProgramData"] ?? ""].filter((d) => d !== "" && existsSync(d)).flatMap((d) => readdirSync(d).filter((n) => /ghost/i.test(n)).map((n) => join(d, n)));

// Everything runs inside runCheck: a failed check throws, every cleanup runs, then it exits once.
// (Not indented: the C# and PowerShell below are literal blocks whose closing '@ must start a line.)
await runCheck(async () => {

if (process.platform !== "win32") fail("smoke", "this checks the Windows install and runs on Windows");
requireThrowawayMachine("smoke");
const { values: args } = parseArgs({
  options: {
    setup: { type: "string" },
    zip: { type: "string" },
    pack: { type: "string" },
    version: { type: "string", default: "" },
    channel: { type: "string", default: "" },
    "standard-user": { type: "boolean", default: false },
    [THROWAWAY.slice(2)]: { type: "boolean", default: false },
  },
});
const setup = resolve(args.setup ?? fail("smoke", "--setup <setup.exe> is required"));
const zip = resolve(args.zip ?? fail("smoke", "--zip <update zip> is required"));
const pack = resolve(args.pack ?? fail("smoke", "--pack <ghost-tv-pack.exe> is required"));
const repo = resolve(import.meta.dirname, "../..");

const local = env("LOCALAPPDATA");
const roaming = env("APPDATA");
const profile = env("USERPROFILE");
const programs = join(local, "Programs");
const root = join(programs, "ghost-tv");
const data = [join(roaming, "ghost-tv"), join(local, "ghost-tv")];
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


/** What sits beside the install folder (the updater's and the setup's working folders). */
/** A user's file beside the install whose name starts like the setup's working entries: never removed. */
const MINE = ".ghost-tv.mine.txt";
const beside = (): string[] => (existsSync(programs) ? readdirSync(programs).filter((n) => n.startsWith(".ghost-tv.") && n !== MINE) : []);

// Generic credentials as the app writes them (CRED_TYPE_GENERIC, this user, this PC).
const CRED = `
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class Cred {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct CREDENTIAL { public int Flags; public int Type; public string TargetName; public string Comment; public long LastWritten; public int CredentialBlobSize; public IntPtr CredentialBlob; public int Persist; public int AttributeCount; public IntPtr Attributes; public string TargetAlias; public string UserName; }
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredWriteW(ref CREDENTIAL c, int flags);
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredReadW(string target, int type, int flags, out IntPtr c);
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredDeleteW(string target, int type, int flags);
  [DllImport("advapi32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CredEnumerateW(string filter, int flags, out int count, out IntPtr list);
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
  public static string List(string filter) {
    int count; IntPtr list; var names = new List<string>();
    if (!CredEnumerateW(filter, 0, out count, out list)) {
      var error = Marshal.GetLastWin32Error();
      // ERROR_NOT_FOUND: no entry matches. Anything else can't say there are none.
      if (error == 1168) return "";
      throw new Exception("CredEnumerateW " + filter + ": " + error);
    }
    for (int i = 0; i < count; i++) {
      var p = Marshal.ReadIntPtr(list, i * IntPtr.Size);
      names.Add(((CREDENTIAL)Marshal.PtrToStructure(p, typeof(CREDENTIAL))).TargetName);
    }
    CredFree(list);
    return string.Join("|", names);
  }
}
'@
`;
const credentials = (call: string): string => powershell(`${CRED}\n${call}`);
const stored = (name: string): boolean => credentials(`[Cred]::Exists('${name}')`) === "True";
const ghostCredentials = (): string[] => credentials("[Cred]::List('ghost-tv.*')").split("|").filter((n) => n !== "");

// An executable's resources, as Windows reads them: its manifest and whether it has an icon group.
const RESOURCES = `
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Res {
  [DllImport("kernel32", SetLastError = true, CharSet = CharSet.Unicode)] static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
  [DllImport("kernel32")] static extern IntPtr FindResourceW(IntPtr module, IntPtr name, IntPtr type);
  [DllImport("kernel32")] static extern IntPtr LoadResource(IntPtr module, IntPtr info);
  [DllImport("kernel32")] static extern IntPtr LockResource(IntPtr data);
  [DllImport("kernel32")] static extern uint SizeofResource(IntPtr module, IntPtr info);
  [DllImport("kernel32")] static extern bool FreeLibrary(IntPtr module);
  static IntPtr Open(string path) {
    // LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE: resources only, no code runs.
    var m = LoadLibraryExW(path, IntPtr.Zero, 0x2 | 0x20);
    if (m == IntPtr.Zero) throw new Exception("LoadLibraryExW " + path + ": " + Marshal.GetLastWin32Error());
    return m;
  }
  public static string Manifest(string path) {
    var m = Open(path);
    var info = FindResourceW(m, (IntPtr)1, (IntPtr)24);
    if (info == IntPtr.Zero) { FreeLibrary(m); return ""; }
    var size = (int)SizeofResource(m, info);
    var bytes = new byte[size];
    Marshal.Copy(LockResource(LoadResource(m, info)), bytes, 0, size);
    FreeLibrary(m);
    return System.Text.Encoding.UTF8.GetString(bytes);
  }
  public static bool HasIcon(string path) {
    var m = Open(path);
    var found = FindResourceW(m, (IntPtr)1, (IntPtr)14) != IntPtr.Zero;
    FreeLibrary(m);
    return found;
  }
}
'@
`;

/** Checks `exe`'s embedded manifest and icon. */
function checkResources(exe: string): void {
  const quote = exe.replaceAll("'", "''");
  const manifest = powershell(`${RESOURCES}\n[Res]::Manifest('${quote}')`);
  for (const [what, needle] of [
    ["asInvoker", /requestedExecutionLevel level="asInvoker"/],
    ["Windows 10/11 in supportedOS", /8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a/],
    ["Windows 7 in supportedOS", /35138b9a-5d96-4fbd-8e2d-a2440225f93a/],
    ["PerMonitorV2", /<dpiAwareness[^>]*>PerMonitorV2</],
    ["longPathAware", /<longPathAware[^>]*>true</],
  ] as const) {
    if (!needle.test(manifest)) fail("manifest", `${basename(exe)}'s manifest has no ${what}:\n${manifest}`);
  }
  if (powershell(`${RESOURCES}\n[Res]::HasIcon('${quote}')`) !== "True") fail("icon", `${basename(exe)} has no icon resource`);
  console.log(`${basename(exe)}: manifest with asInvoker, supportedOS (7 to 11), PerMonitorV2, longPathAware; icon resource`);
}

const startMenu = powershell("[Environment]::GetFolderPath('Programs')");
const shortcut = join(startMenu, "ghost-tv.lnk");
const testCredentials = ["ghost-tv.youtube-session", "ghost-tv.youtube-session.part-a1", "ghost-tv.youtube-session.part-b2", "ghost-tv.twitch-session", "ghost-tv.twitch-web-session"];
const other = "ghost-tv.smoke-not-ours";

// Before anything is written: the account must have no ghost-tv install, data or sign-ins.
step("a clean account, on a machine that can be thrown away");
if (existsSync(root) || entry() !== null) fail("clean", `ghost-tv is already installed for this account (${root}); nothing was changed`);
if (data.some((d) => existsSync(d))) fail("clean", `ghost-tv's data is here (${data.filter((d) => existsSync(d)).join(", ")}); nothing was changed`);
const existing = ghostCredentials();
if (existing.length > 0) fail("clean", `Credential Manager has ghost-tv entries (${existing.join(", ")}); nothing was changed`);
console.log(`install folder: ${root}\nStart menu: ${startMenu}`);
/** The Credential Manager entries this run wrote: the only ones it deletes when it ends. */
const wrote = new Set<string>();
const writeCredential = (name: string): void => {
  wrote.add(name);
  credentials(`[Cred]::Write('${name}')`);
};

try {

  step("rights");
  // System32's, not Git's coreutils one earlier on PATH.
  const who = run(join(env("SystemRoot"), "System32", "whoami.exe"), ["/groups", "/fo", "csv", "/nh"]);
  const groups = who.stdout.split(/\r?\n/);
  const label = groups.find((l) => l.includes("S-1-16-")) ?? `(no integrity label; whoami exit ${who.status}: ${who.stderr || who.stdout.slice(0, 200)})`;
  const admins = groups.find((l) => l.includes("S-1-5-32-544")) ?? "(not in Administrators)";
  console.log(`integrity: ${label}\nAdministrators: ${admins}`);
  const privileges = run(join(env("SystemRoot"), "System32", "whoami.exe"), ["/priv", "/fo", "csv", "/nh"]).stdout.split(/\r?\n/).filter((l) => l !== "").map((l) => l.split(",")[0]?.replaceAll('"', "") ?? "");
  console.log(`privileges: ${privileges.join(" ")}`);
  // The proof: what only an administrator may write is refused. Both are removed again if it wasn't.
  const probeKey = String.raw`HKLM\Software\GhostTvSmokeProbe`;
  const keyWritten = run("reg.exe", ["add", probeKey, "/f"]).status === 0;
  if (keyWritten) run("reg.exe", ["delete", probeKey, "/f"]);
  // Program Files, not ProgramData: a standard user may create folders in ProgramData.
  const probeDir = join(env("ProgramFiles"), "ghost-tv-smoke-probe");
  let dirWritten = false;
  try {
    mkdirSync(probeDir);
    dirWritten = true;
    rmSync(probeDir, { recursive: true, force: true });
  } catch {
    dirWritten = false;
  }
  console.log(`writing ${probeKey}: ${keyWritten ? "allowed" : "refused"}; creating ${probeDir}: ${dirWritten ? "allowed" : "refused"}`);
  if (args["standard-user"] && (keyWritten || dirWritten)) fail("rights", "this should run with a standard user's rights (as-standard-user.ts), but it could write to HKLM or Program Files");
  if (args["standard-user"]) summary(`- Ran with a standard user's rights: writing ${probeKey} and creating ${probeDir} were refused`);
  const machineBefore = machineKeys();
  const foldersBefore = machineFolders();

  step("the setup's resources: its manifest asks for no administrator; its icon");
  checkResources(setup);

  step("a damaged setup refuses to run, and doesn't uninstall");
  for (const [what, damage] of [["cut short by 100 bytes", (f: string) => truncateSync(f, statSync(f).size - 100)], ["with 5 bytes added", (f: string) => writeFileSync(f, "12345", { flag: "a" })]] as const) {
    const copy = join(logs, `damaged-${basename(setup)}`);
    copyFileSync(setup, copy);
    damage(copy);
    const code = setupRun(copy, ["--silent"]);
    if (code !== 4) fail("damaged", `a setup ${what} exited ${code}, expected 4 (damaged)`);
    if (existsSync(root)) fail("damaged", "a damaged setup installed something");
    console.log(`${what}: exit 4, nothing installed`);
  }

  step("a folder that holds files and isn't ghost-tv's is never installed into");
  const foreign = join(logs, "Documents");
  mkdirSync(join(foreign, "Taxes"), { recursive: true });
  writeFileSync(join(foreign, "Taxes", "2025.pdf"), "keep me");
  if (setupRun(setup, ["--silent", "--dir", foreign]) !== 1) fail("foreign", "installing into a folder with someone's files didn't fail");
  if (readFileSync(join(foreign, "Taxes", "2025.pdf"), "utf8") !== "keep me" || files(foreign).join() !== "Taxes/2025.pdf") fail("foreign", "the folder's files changed");
  console.log("refused, the folder's files intact");
  const empty = join(logs, "Media");
  mkdirSync(empty);
  // A user's file beside the custom folder, named like the setup's working entries.
  const notes = join(logs, ".Media.notes.txt");
  writeFileSync(notes, "keep me");
  if (setupRun(setup, ["--silent", "--dir", empty]) !== 0) fail("empty", "installing into an empty folder failed");
  if (setupRun(join(empty, "ghost-tv-uninstall.exe"), ["--silent"]) !== 0 || existsSync(empty)) fail("empty", "the install in an empty folder didn't uninstall");
  if (entry() !== null) fail("empty", "the uninstall entry stayed");
  if (!existsSync(notes) || readFileSync(notes, "utf8") !== "keep me") fail("beside", `the uninstall deleted ${notes}, a file beside the install that isn't its`);
  console.log(`an empty folder: installed, then uninstalled; ${basename(notes)} beside it kept`);

  step("silent install");
  if (setupRun(setup, ["--silent"]) !== 0) fail("install", "the silent install failed");
  const installed = files(root);
  const expected = run(join(env("SystemRoot"), "System32", "tar.exe"), ["-tf", zip]).stdout.split(/\r?\n/).filter((l) => l !== "" && !l.endsWith("/")).toSorted();
  if (installed.join("\n") !== expected.join("\n")) fail("layout", `the install isn't the update zip: only installed [${missingFrom(installed, expected)}], only in the zip [${missingFrom(expected, installed)}]`);
  const check = run(pack, ["check", root]);
  if (check.status !== 0) fail("layout", check.stderr);
  const top = readdirSync(root).toSorted();
  console.log(`${installed.length} files, the same as the zip; top level: ${top.join(", ")}`);
  summary(`- Installed into \`${root}\`: ${installed.length} files (${top.join(", ")})`);
  if (beside().length > 0) fail("install", `left beside the install: ${beside().join(", ")}`);
  checkResources(join(root, "ghost-tv.exe"));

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
  if (!/^\d{8}$/.test(values.get("InstallDate") ?? "")) fail("entry", `InstallDate is '${values.get("InstallDate") ?? "missing"}'`);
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

  step("ghost-tv.exe --version, redirected and in a console window");
  const versionLine = run(join(root, "ghost-tv.exe"), ["--version"]);
  const wantVersion = args.version === "" ? null : `ghost-tv ${args.version}${args.channel === "" ? "" : ` (${args.channel})`}`;
  if (versionLine.status !== 0 || (wantVersion !== null ? versionLine.stdout !== wantVersion : !versionLine.stdout.startsWith("ghost-tv "))) {
    fail("version", `printed '${versionLine.stdout}' (exit ${versionLine.status}), expected '${wantVersion ?? "ghost-tv <version>"}'`);
  }
  console.log(`redirected: ${versionLine.stdout}`);
  // A new console window runs it as a person would in cmd, with nothing redirected, and reads the
  // window's text back.
  const screen = join(logs, "console.txt");
  const inConsole = join(logs, "console.ps1");
  writeFileSync(inConsole, [
    `& '${join(root, "ghost-tv.exe").replaceAll("'", "''")}' --version`,
    "Start-Sleep -Seconds 3",
    "$size = $Host.UI.RawUI.BufferSize",
    "$rect = New-Object System.Management.Automation.Host.Rectangle 0, 0, ($size.Width - 1), ($Host.UI.RawUI.CursorPosition.Y + 1)",
    "$cells = $Host.UI.RawUI.GetBufferContents($rect)",
    "$text = for ($y = 0; $y -le $cells.GetUpperBound(0); $y++) { -join (0..$cells.GetUpperBound(1) | ForEach-Object { $cells[$y, $_].Character }) }",
    `($text -join "\`n") | Out-File -Encoding utf8 '${screen.replaceAll("'", "''")}'`,
  ].join("\r\n"));
  powershell(`Start-Process powershell.exe -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','${inConsole.replaceAll("'", "''")}' -Wait`);
  const shown = existsSync(screen) ? readFileSync(screen, "utf8") : "";
  if (!shown.includes(wantVersion ?? "ghost-tv ")) fail("version", `the console window shows no '${wantVersion ?? "ghost-tv <version>"}':\n${shown.trim()}`);
  console.log(`in a console window: ${shown.split(/\r?\n/).find((l) => l.includes("ghost-tv "))?.trim() ?? ""}`);
  summary(`- \`ghost-tv.exe --version\`: ${versionLine.stdout}, redirected and in a console window`);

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

  step("Streamlink's Python loads its TLS library and runtime from the install");
  const python = join(root, "tools", "streamlink", "Python", "python.exe");
  const tls = spawn(python, ["-c", "import ssl, sys, time; print(ssl.OPENSSL_VERSION, flush=True); time.sleep(10)"], { stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  let tlsOut = "";
  tls.stdout.on("data", (chunk: Buffer) => (tlsOut += chunk.toString()));
  tls.stderr.on("data", (chunk: Buffer) => (tlsOut += chunk.toString()));
  await sleep(5000);
  const tlsModules = tls.exitCode === null ? powershell(`(Get-Process -Id ${tls.pid}).Modules | Where-Object { $_.ModuleName -match '^(vcruntime140|libcrypto-3|libssl-3)' } | ForEach-Object { $_.FileName }`) : "";
  run("taskkill.exe", ["/PID", String(tls.pid), "/T", "/F"]);
  console.log(`${tlsOut.trim()}\n${tlsModules}`);
  const loaded = tlsModules.split(/\r?\n/).filter((l) => l !== "");
  for (const module of ["vcruntime140.dll", "libcrypto-3.dll"]) {
    const at = loaded.find((l) => l.toLowerCase().endsWith(`\\${module}`));
    if (at === undefined) fail("tls", `Streamlink's Python didn't load ${module} (${tlsOut.trim() || "no output"})`);
    if (!at.toLowerCase().startsWith(`${root.toLowerCase()}\\`)) fail("tls", `Streamlink's Python loaded ${module} from ${at}, outside the install`);
  }
  summary(`- Streamlink's Python: ${loaded.map((l) => l.slice(root.length + 1)).join(", ")} (from the install)`);

  step("yt-dlp loads the Visual C++ runtime from the install");
  // `--batch-file -` reads every URL from stdin before it does anything: with stdin held open it
  // waits, contacting no site, with its Python loaded.
  const ytDlpWaiting = spawn(join(root, "tools", "yt-dlp", "yt-dlp.exe"), ["--ignore-config", "--batch-file", "-"], { stdio: ["pipe", "ignore", "ignore"], windowsHide: true });
  try {
    await sleep(5000);
    if (ytDlpWaiting.exitCode !== null) fail("yt-dlp", `yt-dlp --batch-file - exited (${ytDlpWaiting.exitCode}) instead of waiting for its input`);
    const ytModules = powershell(`(Get-Process -Id ${ytDlpWaiting.pid}).Modules | Where-Object { $_.ModuleName -like 'vcruntime140*' } | ForEach-Object { $_.FileName }`);
    console.log(ytModules.trim());
    const ytRuntime = ytModules.split(/\r?\n/).find((l) => l.toLowerCase().endsWith("\\vcruntime140.dll"));
    if (ytRuntime === undefined) fail("yt-dlp", "yt-dlp didn't load vcruntime140.dll");
    if (!ytRuntime.toLowerCase().startsWith(`${root.toLowerCase()}\\`)) fail("yt-dlp", `yt-dlp loaded vcruntime140.dll from ${ytRuntime}, outside the install`);
    summary(`- yt-dlp: ${ytRuntime.slice(root.length + 1)} (from the install)`);
  } finally {
    run("taskkill.exe", ["/PID", String(ytDlpWaiting.pid), "/T", "/F"]);
  }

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
  const mode = run(process.execPath, [join(repo, "scripts", "windows", "release-mode.ts"), join(root, "ghost-tv.exe"), args.version, args.channel, THROWAWAY], { cwd: repo, timeoutMs: 600_000 });
  console.log(mode.stdout, mode.stderr);
  if (mode.status !== 0) fail("release mode", `exit ${mode.status}`);

  step("an upgrade in place keeps the user's data");
  for (const d of data) {
    mkdirSync(d, { recursive: true });
    writeFileSync(join(d, "smoke-marker"), "kept");
  }
  const exeBefore = statSync(join(root, "ghost-tv.exe"));
  await sleep(1100);
  if (setupRun(setup, ["--silent"]) !== 0) fail("upgrade", "installing over the install failed");
  if (files(root).join("\n") !== expected.join("\n")) fail("upgrade", "the folder after the upgrade isn't the zip");
  if (beside().length > 0) fail("upgrade", `left beside the install: ${beside().join(", ")}`);
  if (!data.every((d) => existsSync(join(d, "smoke-marker")))) fail("upgrade", "the user's data went");
  const exeAfter = statSync(join(root, "ghost-tv.exe"));
  if (exeAfter.mtimeMs === exeBefore.mtimeMs && exeAfter.birthtimeMs === exeBefore.birthtimeMs) fail("upgrade", "ghost-tv.exe wasn't written again");
  console.log("replaced: ghost-tv.exe written again; data kept");

  step("files that aren't ghost-tv's in the install folder: a silent run refuses, a question defaults to No");
  mkdirSync(join(root, "Photos"));
  writeFileSync(join(root, "Photos", "kid.jpg"), "keep me");
  const withPhoto = [...expected, "Photos/kid.jpg"].toSorted();
  const foreignRuns: [string, string, string[], number][] = [
    ["silent setup", setup, ["--silent"], 8],
    ["setup through its dialogs", setup, ["--test-dialogs", "2"], 5],
    ["silent uninstall", join(root, "ghost-tv-uninstall.exe"), ["--silent"], 8],
    ["uninstall through its dialogs", join(root, "ghost-tv-uninstall.exe"), ["--test-dialogs", "2"], 5],
  ];
  for (const [what, program, flags, wantExit] of foreignRuns) {
    const code = setupRun(program, flags);
    if (code !== wantExit) fail("foreign files", `${what} with Photos\\kid.jpg in the install: exit ${code}, expected ${wantExit}`);
    if (files(root).filter((f) => !f.includes("__pycache__")).join("\n") !== withPhoto.join("\n") || readFileSync(join(root, "Photos", "kid.jpg"), "utf8") !== "keep me") {
      fail("foreign files", `${what} changed the install folder`);
    }
    if (entry() === null) fail("foreign files", `${what} removed the uninstall entry`);
  }
  rmSync(join(root, "Photos"), { recursive: true });
  console.log("Photos\\kid.jpg in the install: silent setup and uninstall exit 8, through their dialogs exit 5 (No); the folder and the entry untouched");
  summary("- A file that isn't ghost-tv's in the install folder: silent setup and uninstall exit 8, the question's default (No) exits 5; nothing changed");

  step("the setup and the uninstaller refuse while ghost-tv, or a program of its, runs from the install");
  const running: [string, string, string[]][] = [
    ["ghost-tv.exe", join(root, "ghost-tv.exe"), []],
    ["qjs.exe", join(root, "tools", "qjs.exe"), ["-e", "for (;;) {}"]],
  ];
  for (const [what, program, flags] of running) {
    const busy = spawn(program, flags, { stdio: "ignore", windowsHide: true });
    await sleep(what === "ghost-tv.exe" ? 5000 : 1500);
    const refusedInstall = setupRun(setup, ["--silent"]);
    const refusedUninstall = setupRun(join(root, "ghost-tv-uninstall.exe"), ["--silent"]);
    run("taskkill.exe", ["/PID", String(busy.pid), "/T", "/F"]);
    if (busy.exitCode === null) await new Promise<void>((done) => busy.once("exit", () => done()));
    if (refusedInstall !== 3 || refusedUninstall !== 3) fail("busy", `with ${what} running: exits ${refusedInstall} and ${refusedUninstall}, expected 3 (ghost-tv is running)`);
    if (files(root).filter((f) => !f.includes("__pycache__")).join("\n") !== expected.join("\n")) fail("busy", "the install changed while refusing");
    console.log(`with ${what} running: both exited 3; the install is untouched`);
  }
  summary("- With `ghost-tv.exe` or a tool running from the install: setup and uninstaller exit 3, install untouched");

  step("uninstall through its dialogs, unattended (--test-dialogs): nothing left in Programs");
  for (const name of [...testCredentials, other]) writeCredential(name);
  if (!testCredentials.every(stored)) fail("credentials", "the test entries weren't stored in Credential Manager");
  writeFileSync(join(programs, MINE), "keep me");
  if (setupRun(join(root, "ghost-tv-uninstall.exe"), ["--test-dialogs", "4"]) !== 0) fail("uninstall", "the uninstall through its dialogs failed");
  const gone = (): string[] => [existsSync(root) ? root : "", entry() !== null ? KEY : "", existsSync(shortcut) ? shortcut : ""].filter((x) => x !== "");
  if (gone().length > 0) fail("uninstall", `still there: ${gone().join(", ")}`);
  if (!data.every((d) => existsSync(join(d, "smoke-marker")))) fail("uninstall", "the user's data went, though the dialog's default keeps it");
  if (!testCredentials.every(stored)) fail("uninstall", "sign-ins went, though the dialog's default keeps them");
  // The moved uninstaller is deleted once it has exited.
  for (let i = 0; i < 40 && beside().length > 0; i++) await sleep(1000);
  if (beside().length > 0) fail("uninstall", `left beside the install: ${beside().join(", ")}`);
  const leftInPrograms = existsSync(programs) ? readdirSync(programs).filter((n) => /ghost/i.test(n) && n !== MINE) : [];
  if (leftInPrograms.length > 0) fail("uninstall", `left in ${programs}: ${leftInPrograms.join(", ")}`);
  if (!existsSync(join(programs, MINE)) || readFileSync(join(programs, MINE), "utf8") !== "keep me") fail("beside", `the uninstall deleted ${MINE}, a file beside the install that isn't its`);
  rmSync(join(programs, MINE));
  console.log(`removed the folder, the shortcut and the entry; data and sign-ins kept; ${MINE} kept; nothing else left in Programs`);
  summary("- Uninstall through its dialogs (unattended): folder, shortcut and entry removed, data and sign-ins kept, nothing left in Programs");

  step("silent uninstall --remove-data removes the data and only ghost-tv's three sign-ins");
  if (setupRun(setup, ["--silent"]) !== 0) fail("reinstall", "the second install failed");
  if (setupRun(join(root, "ghost-tv-uninstall.exe"), ["--silent", "--remove-data"]) !== 0) fail("uninstall", "uninstall --remove-data failed");
  if (gone().length > 0) fail("uninstall", `still there: ${gone().join(", ")}`);
  if (data.some((d) => existsSync(d))) fail("uninstall", `data left: ${data.filter((d) => existsSync(d)).join(", ")}`);
  for (const name of testCredentials) if (stored(name)) fail("uninstall", `${name} is still in Credential Manager`);
  if (!stored(other)) fail("uninstall", `${other}, not one of the app's entries, was deleted`);
  for (let i = 0; i < 40 && beside().length > 0; i++) await sleep(1000);
  if (beside().length > 0) fail("uninstall", `left beside the install: ${beside().join(", ")}`);
  console.log(`removed: ${testCredentials.join(", ")}; kept: ${other}`);
  summary(`- Uninstall with --remove-data: data folders and ${testCredentials.join(", ")} removed; ${other} kept`);

  step("nothing outside the profile, nothing under HKLM");
  if (machineKeys() !== machineBefore) fail("machine", "the uninstall keys under HKLM changed");
  const foldersAfter = machineFolders();
  if (foldersAfter.join() !== foldersBefore.join()) fail("machine", `new folders: ${foldersAfter.filter((f) => !foldersBefore.includes(f)).join(", ")}`);
  console.log("HKLM's uninstall keys and Program Files / ProgramData unchanged");
  console.log("\nsmoke: all checks passed");
} finally {
  // Never leave this run's Credential Manager entries behind, whatever failed; never any other.
  try {
    if (wrote.size > 0) credentials([...wrote].map((name) => `[Cred]::Delete('${name}')`).join("\n"));
  } catch (error) {
    console.error(`couldn't delete the test's Credential Manager entries: ${error instanceof Error ? error.message : String(error)}`);
  }
}
});

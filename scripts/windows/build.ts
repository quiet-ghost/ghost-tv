/**
 * Builds ghost-tv's Windows install folder, its update zip and its setup, on Windows, from a clean
 * checkout (docs/releasing.md, "Windows"). The release workflow's `windows` job runs it.
 *
 * Usage: node scripts/windows/build.ts --runtime <runtime.yml's libmpv-*-windows-x64.zip> [--out <dir>]
 *
 * Needs the toolchain rust-toolchain.toml pins, Visual Studio's C++ tools (the MSVC linker and the
 * Visual C++ runtime), Node and npm, Bun at the version sidecars/package.json pins, and
 * cargo-about 0.9.3. Builds in GHOST_TV_CHANNEL, GHOST_TV_SENTRY_DSN_APP, GHOST_TV_SENTRY_DSN_WORKER,
 * GHOST_TV_UPDATE_PUBKEY, GHOST_TV_UPDATE_PUBKEY_SPARE, GHOST_TV_TOOLS_PUBKEY and
 * GHOST_TV_TOOLS_PUBKEY_SPARE when set (a release build without the
 * update keys needs a channel to compile). A development version (0.0.0-dev-N) needs
 * GHOST_TV_DEV_PUBKEY and GHOST_TV_DEV_PUBKEY_SPARE instead of the update keys, and takes
 * GHOST_TV_CHANGE, what changed.
 *
 * Writes to --out (default target/windows/dist):
 *   ghost-tv-<version>-windows-x86_64-setup.exe   the per-user setup (the zip inside)
 *   ghost-tv-<version>-windows-x86_64.zip         the install folder, the updater's windows-x86_64 target
 *   THIRD_PARTY_NOTICES-windows.md                the notices the install carries (with the Visual C++ runtime's version)
 *   debug/ghost_tv.pdb                            the app's debug info, for Sentry; never shipped
 *   debug/ghost_tv.src.zip                        the sources that PDB names, for Sentry; never shipped
 *   ci/ghost-tv-pack.exe                          the packing tool, for the smoke test
 */
import { execFileSync, type ExecFileSyncOptions } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { importsOf, VC_RUNTIME } from "./pe.ts";
import { SHIPPED, fetchPin, pin, readPins, toolVersions } from "./pins.ts";
import { WINDOWS_DLLS } from "./system-dlls.ts";
import { scan, type Scan } from "./dll-scan.ts";

const root = resolve(import.meta.dirname, "../..");

function fail(message: string): never {
  console.error(`::error::windows build: ${message}`);
  process.exit(1);
}

if (process.platform !== "win32") fail("this builds the Windows install and runs on Windows; on Linux, see scripts/appimage/build.sh");

const { values } = parseArgs({ options: { runtime: { type: "string" }, out: { type: "string" } } });
const runtimeZip = resolve(values.runtime ?? fail("--runtime <libmpv-*-windows-x64.zip> is required (docs/runtime-builds.md)"));
const out = resolve(values.out ?? join(root, "target", "windows", "dist"));
const work = join(root, "target", "windows");

const version = /\[workspace\.package\][^[]*?\nversion = "([^"]+)"/.exec(readFileSync(join(root, "Cargo.toml"), "utf8"))?.[1] ?? fail("no version in Cargo.toml's [workspace.package]");
const stem = `ghost-tv-${version}-windows-x86_64`;
const system32 = join(process.env["SystemRoot"] ?? "C:\\Windows", "System32");
// Windows' own bsdtar reads zip; Git's GNU tar on PATH doesn't.
const tar = join(system32, "tar.exe");

function step(what: string): void {
  console.log(`\n== ${what}`);
}

function run(command: string, args: readonly string[], options: ExecFileSyncOptions = {}): void {
  // npm is npm.cmd on Windows, which only a shell starts; the arguments here are fixed.
  const shell = command === "npm";
  try {
    execFileSync(command, args, { cwd: root, stdio: "inherit", shell, ...options });
  } catch {
    fail(`${command} ${args.join(" ")} failed (its output is above)`);
  }
}

function output(command: string, args: readonly string[]): string {
  return execFileSync(command, args, { cwd: root, encoding: "utf8" }).trim();
}

// ── Inputs ─────────────────────────────────────────────────────────────────────────────────
step("pinned downloads (scripts/windows/pins.txt)");
const pins = readPins();
const bunPinned = /"packageManager":\s*"bun@([^"]+)"/.exec(readFileSync(join(root, "sidecars", "package.json"), "utf8"))?.[1];
if (pin(pins, "bun-license").version !== bunPinned) fail(`pins.txt has Bun's licence for ${pin(pins, "bun-license").version}, but sidecars/package.json pins bun@${bunPinned}: update the bun-license pin`);
const linuxYtDlp = /^yt-dlp (\S+) /m.exec(readFileSync(join(root, "scripts", "appimage", "pins.txt"), "utf8"))?.[1];
if (pin(pins, "yt-dlp").version !== linuxYtDlp) fail(`yt-dlp is ${pin(pins, "yt-dlp").version} here and ${linuxYtDlp} in scripts/appimage/pins.txt; a release attaches one version's source, so pin the same`);
const downloads = join(work, "downloads");
const fetched = new Map<string, string>();
for (const p of pins.filter((each) => SHIPPED.some((name) => name === each.name))) fetched.set(p.name, await fetchPin(downloads, p));
const download = (name: string): string => fetched.get(name) ?? fail(`${name} wasn't downloaded`);
// Not shipped: bundles the PDB's sources for Sentry, near the end. Fetched now, so a download that
// fails stops the build before the long part.
const sentryCli = await fetchPin(downloads, pin(pins, "sentry-cli"));

step("runtime package");
const sums = join(dirname(runtimeZip), "SHA256SUMS");
if (existsSync(sums)) {
  const line = readFileSync(sums, "utf8").split("\n").find((l) => l.trim().endsWith(basename(runtimeZip)));
  const expected = line?.split(/\s+/)[0];
  const actual = createHash("sha256").update(readFileSync(runtimeZip)).digest("hex");
  if (expected !== actual) fail(`${basename(runtimeZip)} has SHA-256 ${actual}, but SHA256SUMS beside it says ${expected ?? "nothing"}`);
}
const runtimeDir = join(work, "runtime");
rmSync(runtimeDir, { recursive: true, force: true });
mkdirSync(runtimeDir, { recursive: true });
run(tar, ["-xf", runtimeZip, "-C", runtimeDir]);
const runtime = [runtimeDir, ...readdirSync(runtimeDir).map((d) => join(runtimeDir, d))].find((d) => existsSync(join(d, "bin", "libmpv-2.dll")))
  ?? fail(`${basename(runtimeZip)} has no bin/libmpv-2.dll`);

// ── Builds ─────────────────────────────────────────────────────────────────────────────────
step("the app (viewer, release)");
const appTarget = join(work, "cargo");
run("cargo", ["build", "--release", "--locked", "-p", "ghost-tv", "--no-default-features"], {
  env: {
    ...process.env,
    CARGO_TARGET_DIR: appTarget,
    // Line tables for Sentry, in the PDB; the exe names only the PDB's file, not this machine's path.
    CARGO_PROFILE_RELEASE_DEBUG: "line-tables-only",
    RUSTFLAGS: "-C link-arg=/PDBALTPATH:%_PDB%",
  },
});
const app = join(appTarget, "release", "ghost-tv.exe");

step("the setup and the packing tool (static C runtime: one file, nothing beside it)");
const setupTarget = join(work, "setup-cargo");
run("cargo", ["build", "--release", "--locked", "-p", "ghost-tv-setup"], {
  env: { ...process.env, CARGO_TARGET_DIR: setupTarget, RUSTFLAGS: "-C target-feature=+crt-static" },
});
const stub = join(setupTarget, "release", "ghost-tv-setup.exe");
const pack = join(setupTarget, "release", "ghost-tv-pack.exe");

step("the YouTube worker (compiled with Bun) and its smoke test");
run("npm", ["ci", "--no-audit", "--no-fund"]);
run("npm", ["run", "build:exe"]);
const worker = join(root, "sidecars", "youtube-worker", "build", "ghost-tv-youtube-worker.exe");
run(process.execPath, [join(root, "sidecars", "youtube-worker", "exe-smoke.ts"), worker]);

step("third-party notices");
run("bun", ["install", "--frozen-lockfile"], { cwd: join(root, "sidecars") });
const notices = join(work, "THIRD_PARTY_NOTICES.md");
run(process.execPath, [join(root, "scripts", "notices.ts"), "--out", notices]);

// ── The install folder ─────────────────────────────────────────────────────────────────────
step("the install folder");
const stage = join(work, "stage");
rmSync(stage, { recursive: true, force: true });
mkdirSync(stage, { recursive: true });
const put = (from: string, to: string): void => {
  mkdirSync(dirname(join(stage, to)), { recursive: true });
  cpSync(from, join(stage, to), { recursive: true });
};
put(app, "ghost-tv.exe");
put(stub, "ghost-tv-uninstall.exe");
put(worker, "ghost-tv-youtube-worker.exe");
// LGPL: beside the exe under their own names, so they can be replaced.
const libraries = readdirSync(join(runtime, "bin")).filter((f) => /^(libmpv-2|(av|sw)[a-z]+-\d+)\.dll$/i.test(f));
for (const lib of libraries) put(join(runtime, "bin", lib), lib);
put(join(runtime, "licenses"), "licenses/runtime");
put(join(runtime, "manifest.json"), "licenses/runtime/manifest.json");
put(join(root, "assets", "ghost-tv.ico"), "ghost-tv.ico");
put(join(root, "LICENSE"), "LICENSE");
put(notices, "THIRD_PARTY_NOTICES.md");
put(download("bun-license"), "bun/LICENSE.md");
put(download("qjs"), "tools/qjs.exe");
// The shipped tools' versions, from the pins, for comparing a tool update against what shipped.
writeFileSync(join(stage, "tools", "versions.txt"), toolVersions(pins));
put(download("qjs-license"), "licenses/quickjs-ng/LICENSE");
mkdirSync(join(stage, "tools", "yt-dlp"), { recursive: true });
run(tar, ["-xf", download("yt-dlp"), "-C", join(stage, "tools", "yt-dlp")]);
const unpacked = join(work, "streamlink");
rmSync(unpacked, { recursive: true, force: true });
mkdirSync(unpacked, { recursive: true });
run(tar, ["-xf", download("streamlink"), "-C", unpacked]);
const [streamlinkDir, ...extra] = readdirSync(unpacked);
if (streamlinkDir === undefined || extra.length > 0) fail(`Streamlink's zip should hold one folder; it has ${readdirSync(unpacked).join(", ")}`);
// Left out: Streamlink's own FFmpeg (GPL). Its absence would mean the zip's layout changed.
if (!existsSync(join(unpacked, streamlinkDir, "ffmpeg", "ffmpeg.exe"))) fail(`Streamlink's zip has no ffmpeg\\ffmpeg.exe to leave out; check its layout before shipping it`);
rmSync(join(unpacked, streamlinkDir, "ffmpeg"), { recursive: true });
renameSync(join(unpacked, streamlinkDir), join(stage, "tools", "streamlink"));

step("each program's and library's DLLs: beside it, loaded with it, or part of every Windows 10");
/** The Visual C++ runtime that ships, from Visual Studio's redistributable folder; at least `MIN_VC`. */
const MIN_VC = [14, 40];
const programFilesX86 = process.env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)";
const vs = output(join(programFilesX86, "Microsoft Visual Studio", "Installer", "vswhere.exe"), ["-latest", "-products", "*", "-property", "installationPath"]);
const vc = (() => {
  const redist = join(vs, "VC", "Redist", "MSVC");
  const versions = existsSync(redist) ? readdirSync(redist).filter((v) => /^\d+\.\d+\.\d+$/.test(v)).toSorted((x, y) => y.localeCompare(x, "en", { numeric: true })) : [];
  for (const redistVersion of versions) {
    const x64 = join(redist, redistVersion, "x64");
    const crt = existsSync(x64) ? readdirSync(x64).find((d) => /^Microsoft\.VC\d+\.CRT$/.test(d)) : undefined;
    if (crt !== undefined) return { dir: join(x64, crt), version: redistVersion };
  }
  return fail(`no Visual C++ runtime under ${redist} (Visual Studio's "C++ build tools" install it)`);
})();
const [vcMajor = 0, vcMinor = 0] = vc.version.split(".").map(Number);
if (vcMajor < (MIN_VC[0] ?? 0) || (vcMajor === MIN_VC[0] && vcMinor < (MIN_VC[1] ?? 0))) fail(`the Visual C++ runtime here is ${vc.version}, older than ${MIN_VC.join(".")}`);
console.log(`Visual C++ redistributable ${vc.version} (${vc.dir})`);
const binaryFiles = (dir: string): string[] =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? binaryFiles(join(dir, e.name)) : /\.(exe|dll|pyd)$/i.test(e.name) ? [join(dir, e.name)] : []));
const scanStage = (): Scan => scan(binaryFiles(stage).map((file) => ({ path: file.slice(stage.length + 1).replaceAll("\\", "/"), imports: importsOf(file) })), WINDOWS_DLLS, VC_RUNTIME);
const added: string[] = [];
for (const [binary, dll] of scanStage().needVc) {
  const here = join(stage, dirname(binary));
  const from = readdirSync(vc.dir).find((f) => f.toLowerCase() === dll.toLowerCase()) ?? fail(`${vc.dir} has no ${dll}, which ${binary} needs`);
  if (!existsSync(join(here, from))) {
    cpSync(join(vc.dir, from), join(here, from));
    added.push(`${join(dirname(binary), from).replaceAll("\\", "/")} (${basename(binary)})`);
  }
}
const checked = scanStage();
const unresolved = [...checked.unknown, ...checked.needVc.map(([binary, dll]) => `${binary} needs ${dll}`)];
if (unresolved.length > 0) fail(`DLLs that are neither beside what needs them, loaded with it, nor in the list of DLLs every Windows 10 has (scripts/windows/system-dlls.ts):\n  ${unresolved.join("\n  ")}`);
console.log(added.length > 0 ? `added the Visual C++ runtime ${vc.version}: ${added.join(", ")}` : "nothing needs the Visual C++ runtime");
console.log(`from Windows: ${[...checked.fromWindows].toSorted().join(" ")}`);
// The install's notices say which Visual C++ runtime ships.
writeFileSync(join(stage, "THIRD_PARTY_NOTICES.md"), `${readFileSync(join(stage, "THIRD_PARTY_NOTICES.md"), "utf8").trimEnd()}\n\n---\n\n## This Windows build\n\n- Microsoft Visual C++ runtime: ${added.length > 0 ? added.map((a) => `\`${a.split(" ")[0]}\``).join(", ") : "none"}, from the Visual C++ Redistributable ${vc.version}.\n`);
const summaryFile = process.env["GITHUB_STEP_SUMMARY"];
if (summaryFile !== undefined && summaryFile !== "") writeFileSync(summaryFile, `Visual C++ redistributable: ${vc.version}; shipped: ${added.join(", ") || "none"}\n\n`, { flag: "a" });

step("check, zip and wrap (ghost-tv-pack)");
rmSync(out, { recursive: true, force: true });
mkdirSync(join(out, "debug"), { recursive: true });
mkdirSync(join(out, "ci"), { recursive: true });
run(pack, ["mark", stage]);
run(pack, ["check", stage]);
const zip = join(out, `${stem}.zip`);
const setup = join(out, `${stem}-setup.exe`);
run(pack, ["zip", stage, zip]);
run(pack, ["setup", stub, zip, setup]);
// Cargo names a binary's PDB after the crate (ghost_tv.pdb), as the exe's debug record does.
const pdb = ["ghost_tv.pdb", "ghost-tv.pdb"].map((f) => join(appTarget, "release", f)).find((f) => existsSync(f)) ?? fail("the app's build left no PDB");
const pdbOut = join(out, "debug", basename(pdb));
cpSync(pdb, pdbOut);
cpSync(pack, join(out, "ci", "ghost-tv-pack.exe"));
cpSync(join(stage, "THIRD_PARTY_NOTICES.md"), join(out, "THIRD_PARTY_NOTICES-windows.md"));

step("the sources the PDB names, for Sentry (sentry-cli debug-files bundle-sources)");
// Here, where the paths the PDB names exist. Only from where this build's sources are: anything
// else bundled would leave this machine with the debug files.
// Imported here: it parses with Effect, which the worker's `npm ci` above installed.
const { bundledPaths, sortByRoot } = await import("./source-bundle.ts");
// It runs after the setup and the zip are written: every file already in --out must be as it was.
const bundle = join(out, "debug", `${basename(pdb, ".pdb")}.src.zip`);
const outFiles = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? outFiles(join(dir, e.name)) : [join(dir, e.name)]));
const digests = (): Map<string, string> => new Map(outFiles(out).filter((f) => f !== bundle).map((f) => [f, createHash("sha256").update(readFileSync(f)).digest("hex")]));
const before = digests();
run(sentryCli, ["debug-files", "bundle-sources", pdbOut]);
const after = digests();
const changed = [...new Set([...before.keys(), ...after.keys()])].filter((f) => before.get(f) !== after.get(f));
if (changed.length > 0) fail(`sentry-cli changed, added or removed files beside the build while bundling sources: ${changed.join(", ")}. Nothing was uploaded; don't use this build, and check the sentry-cli pin.`);
if (!existsSync(bundle)) fail(`sentry-cli wrote no ${basename(bundle)} beside ${basename(pdb)}`);
console.log(`sentry-cli left the ${before.size} files already in ${out} as they were`);
const cargoHome = process.env["CARGO_HOME"] ?? join(homedir(), ".cargo");
const rustupHome = process.env["RUSTUP_HOME"] ?? join(homedir(), ".rustup");
const sourceRoots = [
  { label: "this repository (and its build folder)", folder: root },
  { label: "Cargo's crates (registry)", folder: join(cargoHome, "registry", "src") },
  { label: "Cargo's crates (git)", folder: join(cargoHome, "git", "checkouts") },
  { label: "the Rust toolchain (its debugger visualizers)", folder: join(rustupHome, "toolchains") },
  { label: "Visual C++ headers", folder: join(vs, "VC", "Tools", "MSVC") },
  { label: "Windows SDK headers", folder: join(programFilesX86, "Windows Kits", "10", "Include") },
];
const sorted = sortByRoot(bundledPaths(execFileSync(tar, ["-xOf", bundle, "manifest.json"], { encoding: "utf8", maxBuffer: 256 * 1024 * 1024 })), sourceRoots);
for (const { label, files } of sorted.counts) console.log(`${String(files).padStart(6)}  ${label}`);
if (sorted.outside.length > 0) {
  fail(`${basename(bundle)} holds ${sorted.outside.length} files from outside this build's sources, which must not go to Sentry; nothing was uploaded. Add the folder to sourceRoots in build.ts only if it belongs there:\n  ${sorted.outside.slice(0, 20).join("\n  ")}`);
}

step("--version");
const channel = process.env["GHOST_TV_CHANNEL"] ?? "";
const expected = `ghost-tv ${version}${channel === "" ? "" : ` (${channel})`}`;
const reported = output(join(stage, "ghost-tv.exe"), ["--version"]);
if (reported !== expected) fail(`ghost-tv.exe --version printed '${reported}', expected '${expected}'`);
console.log(reported);

const size = (file: string): string => `${(statSync(file).size / 1_048_576).toFixed(1)} MiB`;
console.log(`\nwindows build: ${basename(setup)} ${size(setup)}, ${basename(zip)} ${size(zip)}, ${basename(pdb)} ${size(pdbOut)}, ${basename(bundle)} ${size(bundle)}`);

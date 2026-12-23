/**
 * The two builds the Windows update check (update-smoke.ts) updates between, made after build.ts
 * in its target folder so only the app's own crate and the updater compile again:
 *
 *   ghost-tv-test-a.exe        the app at the workspace's version (A)
 *   ghost-tv-test-b.exe        the app at the next patch version (B)
 *   update-test-key.json       the throwaway key both are built with, and its secret, to sign the
 *                              check's loopback feed
 *   update-test-versions.json  { "a": A, "b": B }
 *
 * Both are release builds with debug assertions on in the app's crate: that's what lets them read a
 * test feed (GHOST_TV_UPDATE_FEED, loopback allowed), as a debug build does; a shipped build has
 * them off and ignores it (docs/releasing.md, "Release mode"). They also print "(dev)" in
 * --version and keep a console. Never shipped: they go only to the CI artifact.
 *
 * Usage: node scripts/windows/update-builds.ts --out <dir>
 */
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { newKey } from "./minisign.ts";

const root = resolve(import.meta.dirname, "../..");

/** A failed step: thrown, so the manifest and lock edits below are always put back. */
class BuildFailure extends Error {}

function fail(message: string): never {
  throw new BuildFailure(message);
}

try {

if (process.platform !== "win32") fail("this builds the Windows app and runs on Windows");
const { values } = parseArgs({ options: { out: { type: "string" } } });
const out = resolve(values.out ?? fail("--out <dir> is required"));
mkdirSync(out, { recursive: true });

const cargoToml = join(root, "Cargo.toml");
const a = /\[workspace\.package\][^[]*?\nversion = "([^"]+)"/.exec(readFileSync(cargoToml, "utf8"))?.[1] ?? fail("no version in Cargo.toml's [workspace.package]");
const [major = 0, minor = 0, patch = 0] = (a.split("-")[0] ?? "").split(".").map(Number);
const b = `${major}.${minor}.${patch + 1}`;
const key = newKey();
writeFileSync(join(out, "update-test-key.json"), JSON.stringify(key));
writeFileSync(join(out, "update-test-versions.json"), JSON.stringify({ a, b }));

const target = join(root, "target", "windows", "cargo");
const env: NodeJS.ProcessEnv = {
  ...process.env,
  // build.ts's settings, so its compiled crates are reused.
  CARGO_TARGET_DIR: target,
  CARGO_PROFILE_RELEASE_DEBUG: "line-tables-only",
  RUSTFLAGS: "-C link-arg=/PDBALTPATH:%_PDB%",
  GHOST_TV_UPDATE_PUBKEY: key.publicKey,
  GHOST_TV_UPDATE_PUBKEY_SPARE: key.publicKey,
};
delete env["GHOST_TV_CHANNEL"];

function build(version: string, name: string): void {
  console.log(`\n== ${name}: ghost-tv ${version}, debug assertions on, the throwaway key`);
  try {
    // Optimised less than a release: the check needs the app to start and quit, not to play fast.
    const profile = ["profile.release.package.ghost-tv.debug-assertions=true", "profile.release.package.ghost-tv.opt-level=1"].flatMap((c) => ["--config", c]);
    execFileSync("cargo", ["build", "--release", "--locked", "-p", "ghost-tv", "--no-default-features", ...profile], { cwd: root, stdio: "inherit", env });
  } catch {
    fail(`the ${name} build failed (its output is above)`);
  }
  const exe = join(out, name);
  copyFileSync(join(target, "release", "ghost-tv.exe"), exe);
  const said = execFileSync(exe, ["--version"], { encoding: "utf8" }).trim();
  if (said !== `ghost-tv ${version} (dev)`) fail(`${name} --version printed '${said}', expected 'ghost-tv ${version} (dev)'`);
  console.log(said);
}

/** The files edited for B, as they were: put back however this ends. */
const edited = new Map<string, string>();
function restore(): void {
  for (const [file, text] of edited) writeFileSync(file, text);
  edited.clear();
}
for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.on(signal, () => {
    restore();
    process.exit(1);
  });
}

/** Replaces the one `from` in `file`, keeping the text before for [`restore`]. */
function edit(file: string, from: string, to: string): void {
  const text = readFileSync(file, "utf8");
  if (text.split(from).length !== 2) fail(`${file} should hold '${from.replaceAll("\n", "\\n")}' once`);
  if (!edited.has(file)) edited.set(file, text);
  writeFileSync(file, text.replace(from, to));
}

build(a, "ghost-tv-test-a.exe");
// B: only the app's crate gets the next version, so only it compiles again.
const manifest = join(root, "apps", "desktop", "Cargo.toml");
const lock = join(root, "Cargo.lock");
try {
  edit(manifest, "\nversion.workspace = true\n", `\nversion = "${b}"\n`);
  edit(lock, `name = "ghost-tv"\nversion = "${a}"\n`, `name = "ghost-tv"\nversion = "${b}"\n`);
  build(b, "ghost-tv-test-b.exe");
} finally {
  restore();
}
console.log(`\nupdate builds: ${a} and ${b} in ${out}`);

} catch (error) {
  if (!(error instanceof BuildFailure)) throw error;
  console.error(`::error::update builds: ${error.message}`);
  process.exitCode = 1;
}

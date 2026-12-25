/**
 * The two builds the Windows update check (update-smoke.ts) updates between, made in build.ts's
 * target folder: after build.ts there, so only the app's own crate and the updater compile again,
 * or with --alone:
 *
 *   ghost-tv-test-a.exe        the app at the workspace's version (A)
 *   ghost-tv-test-b.exe        the app at the next version (B, scripts/release/update-pair.ts)
 *   update-test-key.json       the throwaway key both are built with, and its secret, to sign the
 *                              check's loopback feed
 *   update-test-versions.json  { "a": A, "b": B }
 *
 * Both are release builds with debug assertions on in the app's crate: that's what lets them read a
 * test feed (GHOST_TV_UPDATE_FEED, loopback allowed), as a debug build does; a shipped build has
 * them off and ignores it (docs/releasing.md, "Release mode"). They also print "(dev)" in
 * --version and keep a console. Never shipped: they go only to CI artifacts. What ships is always
 * built with Cargo.toml's release profile.
 *
 * The throwaway key stands in for the keys of the version's channel: GHOST_TV_DEV_PUBKEY* for a
 * development version (0.0.0-dev-N), GHOST_TV_UPDATE_PUBKEY* for a stable one.
 *
 * Usage: node scripts/windows/update-builds.ts --out <dir> [--alone]
 *
 * --alone says build.ts didn't run before in this target folder. With no compiled crates to reuse,
 * these builds go without LTO, which makes them much quicker from nothing.
 */
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { BuildFailure, nextVersion, testBuildEnv, withAppVersion, workspaceVersion } from "../release/update-pair.ts";
import { newKey } from "./minisign.ts";

const root = resolve(import.meta.dirname, "../..");

function fail(message: string): never {
  throw new BuildFailure(message);
}

try {

if (process.platform !== "win32") fail("this builds the Windows app and runs on Windows");
const { values } = parseArgs({ options: { out: { type: "string" }, alone: { type: "boolean", default: false } } });
const out = resolve(values.out ?? fail("--out <dir> is required"));
mkdirSync(out, { recursive: true });

const a = workspaceVersion(root);
const b = nextVersion(a);
const key = newKey();
writeFileSync(join(out, "update-test-key.json"), JSON.stringify(key));
writeFileSync(join(out, "update-test-versions.json"), JSON.stringify({ a, b }));

const target = join(root, "target", "windows", "cargo");
const settings: NodeJS.ProcessEnv = {
  ...process.env,
  // build.ts's settings, so its compiled crates are reused.
  CARGO_TARGET_DIR: target,
  CARGO_PROFILE_RELEASE_DEBUG: "line-tables-only",
  RUSTFLAGS: "-C link-arg=/PDBALTPATH:%_PDB%",
};
if (values.alone) settings["CARGO_PROFILE_RELEASE_LTO"] = "off";
const env = testBuildEnv(settings, a, key.publicKey);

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

build(a, "ghost-tv-test-a.exe");
withAppVersion(root, a, b, () => build(b, "ghost-tv-test-b.exe"));
console.log(`\nupdate builds: ${a} and ${b} in ${out}`);

} catch (error) {
  if (!(error instanceof BuildFailure)) throw error;
  console.error(`::error::update builds: ${error.message}`);
  process.exitCode = 1;
}

/**
 * The two builds the Linux update check (update-smoke.ts) updates between, made after build.sh in
 * its target folder so only the app's own crate and the updater compile again:
 *
 *   ghost-tv-test-a            the app at the workspace's version (A), stripped
 *   ghost-tv-test-b            the app at the next version (B, scripts/release/update-pair.ts)
 *   update-test-key.json       the throwaway key both are built with, and its secret, to sign the
 *                              check's loopback feed
 *   update-test-versions.json  { "a": A, "b": B }
 *
 * As the Windows pair (scripts/windows/update-builds.ts): release builds with debug assertions on
 * in the app's crate, so they read a test feed, and the throwaway key as their channel's keys.
 * Never shipped.
 *
 * They're built by build-app.sh in the AppImage's manylinux container, so they run where it does.
 * --native builds with this machine's cargo instead (CARGO_TARGET_DIR is honoured), for a run here.
 *
 * Usage: node scripts/appimage/update-builds.ts --runtime <unpacked runtime dir> --out <dir> [--native]
 *   --runtime  runtime.yml's package unpacked (build.sh leaves it in target/appimage/runtime);
 *              for the container it has to be inside the repository
 */
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import { BuildFailure, nextVersion, publicKeyVariables, testBuildEnv, withAppVersion, workspaceVersion } from "../release/update-pair.ts";
import { newKey } from "../windows/minisign.ts";

const root = resolve(import.meta.dirname, "../..");

function fail(message: string): never {
  throw new BuildFailure(message);
}

function run(command: string, args: readonly string[], env: NodeJS.ProcessEnv = process.env): void {
  try {
    execFileSync(command, args, { cwd: root, stdio: "inherit", env });
  } catch {
    fail(`${command} ${args.join(" ")} failed (its output is above)`);
  }
}

try {

if (process.platform !== "linux") fail("this builds the Linux app; on Windows, see scripts/windows/update-builds.ts");
const { values } = parseArgs({ options: { runtime: { type: "string" }, out: { type: "string" }, native: { type: "boolean", default: false } } });
const runtime = resolve(values.runtime ?? fail("--runtime <unpacked runtime dir> is required"));
const out = resolve(values.out ?? fail("--out <dir> is required"));
if (!existsSync(join(runtime, "lib"))) fail(`${runtime} has no lib folder; it should be runtime.yml's package, unpacked`);
mkdirSync(out, { recursive: true });

const a = workspaceVersion(root);
const b = nextVersion(a);
const key = newKey();
writeFileSync(join(out, "update-test-key.json"), JSON.stringify(key));
writeFileSync(join(out, "update-test-versions.json"), JSON.stringify({ a, b }));
const pair = (build: (version: string, name: string) => void) => {
  build(a, "ghost-tv-test-a");
  withAppVersion(root, a, b, () => build(b, "ghost-tv-test-b"));
};

if (values.native) {
  const target = resolve(root, process.env["CARGO_TARGET_DIR"] ?? "target");
  const env = testBuildEnv(
    {
      ...process.env,
      CARGO_TARGET_DIR: target,
      // The AppImage's library path, so the binary finds the runtime once it's packed.
      RUSTFLAGS: `-L native=${runtime}/lib -C link-arg=-Wl,-rpath,$ORIGIN/../lib`,
    },
    a,
    key.publicKey,
  );
  pair((version, name) => {
    console.log(`\n== ${name}: ghost-tv ${version}, debug assertions on, the throwaway key`);
    const profile = ["profile.release.package.ghost-tv.debug-assertions=true", "profile.release.package.ghost-tv.opt-level=1"].flatMap((c) => ["--config", c]);
    run("cargo", ["build", "--release", "--locked", "-p", "ghost-tv", "--no-default-features", ...profile], env);
    const binary = join(out, name);
    run("objcopy", ["--strip-all", join(target, "release", "ghost-tv"), binary]);
    chmodSync(binary, 0o755);
    const said = execFileSync(binary, ["--version"], { encoding: "utf8", env: { ...process.env, LD_LIBRARY_PATH: join(runtime, "lib") } }).trim();
    if (said !== `ghost-tv ${version} (dev)`) fail(`${name} --version printed '${said}', expected 'ghost-tv ${version} (dev)'`);
    console.log(said);
  });
} else {
  const inside = relative(root, runtime);
  if (inside.startsWith("..")) fail(`${runtime} is outside the repository, which is all the build container sees`);
  const image = /^ {2}MANYLINUX_IMAGE: (.+)$/m.exec(readFileSync(join(root, ".github", "workflows", "runtime.yml"), "utf8"))?.[1] ?? fail("no MANYLINUX_IMAGE in .github/workflows/runtime.yml");
  // One container for both builds, so its tools are installed once. It takes only the settings
  // named here: no build channel and no Sentry DSN reaches a test build.
  const container = `ghost-tv-update-builds-${process.pid}`;
  const [currentKey, spareKey] = publicKeyVariables(a);
  const env = testBuildEnv(process.env, a, key.publicKey);
  const user = [`HOST_UID=${process.getuid?.() ?? 0}`, `HOST_GID=${process.getgid?.() ?? 0}`];
  const passed = [...user, currentKey, spareKey, "GHOST_TV_CHANGE", "GHOST_TV_TOOLS_PUBKEY", "GHOST_TV_TOOLS_PUBKEY_SPARE"].flatMap((v) => ["-e", v]);
  /** build-app.sh's output folder, under target so the container's chown covers it. */
  const built = join("target", "appimage", "update-builds");
  const build = (version: string, name: string) => {
    console.log(`\n== ${name}: ghost-tv ${version}, debug assertions on, the throwaway key`);
    run("docker", ["exec", container, "scripts/appimage/build-app.sh", inside, built, "--test-build", name, version]);
    copyFileSync(join(root, built, name), join(out, name));
    chmodSync(join(out, name), 0o755);
  };
  // Removed below; the limit ends it should this process be killed first.
  run("docker", ["run", "-d", "--rm", "--name", container, "-v", `${root}:/w`, "-w", "/w", ...passed, image, "sleep", "7200"], env);
  try {
    pair(build);
  } finally {
    run("docker", ["rm", "-f", container]);
  }
}
console.log(`\nupdate builds: ${a} and ${b} in ${out}`);

} catch (error) {
  if (!(error instanceof BuildFailure)) throw error;
  console.error(`::error::update builds: ${error.message}`);
  process.exitCode = 1;
}

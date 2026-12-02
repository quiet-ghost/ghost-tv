/**
 * The snapshot gate (docs/architecture-plan.md §11): renders every headless scene registered in
 * the app (`ghost-tv --list-scenes`, then `--snap <png> --scene <name>`) with a base build and
 * this tree's build, and reports each scene's pixel difference (ImageMagick `compare -metric AE`).
 *
 * Usage: node scripts/snap-diff.ts [--base <git rev>] [--base-bin <path>] [--head-bin <path>]
 *                                  [--out <dir>] [--max-percent <n>] [--viewer]
 *   --base       the rev to compare with (default origin/master). It is checked out in a
 *                temporary git worktree under target/snap-diff/ and built with its own target
 *                dir (target/snap-diff/base-target), kept between runs so rebuilds are quick.
 *   --base-bin, --head-bin  use these ghost-tv binaries instead of building.
 *   --out        where the PNGs and diff images go (default target/snap-diff/<timestamp>).
 *   --max-percent  the most pixels a scene may change, in percent (default 0.5, the gate for
 *                pure moves; 0 demands identical renders).
 *   --viewer     this tree's build is the viewer (`--no-default-features`: no streamer tools), so
 *                the base's `stream-*` scenes are expected to be missing from it.
 *
 * Exits 1 when a scene fails to render, exists in only one build, or changes more than allowed.
 * Renders and compares on this machine's GPU (or software adapter), so both sides match.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { cargoMetadata, root } from "./lib/repo.ts";

interface Options {
  readonly base: string;
  readonly baseBin: string | null;
  readonly headBin: string | null;
  readonly out: string;
  readonly maxPercent: number;
  readonly viewer: boolean;
}

function parseOptions(argv: readonly string[]): Options {
  const value = (flag: string): string | null => {
    const at = argv.indexOf(flag);
    if (at === -1) return null;
    const next = argv[at + 1];
    if (next === undefined || next.startsWith("--")) fail(`${flag} needs a value`);
    return next;
  };
  const known = new Set(["--base", "--base-bin", "--head-bin", "--out", "--max-percent", "--viewer"]);
  const switches = new Set(["--viewer"]);
  argv.forEach((arg, i) => {
    if (arg.startsWith("--") && !known.has(arg)) fail(`unknown option ${arg} (see the top of scripts/snap-diff.ts)`);
    const previous = argv[i - 1] ?? "";
    if (!arg.startsWith("--") && (!known.has(previous) || switches.has(previous))) fail(`unexpected argument ${arg}`);
  });
  const maxPercent = Number(value("--max-percent") ?? "0.5");
  if (!Number.isFinite(maxPercent) || maxPercent < 0) fail("--max-percent takes a number of percent, 0 or more");
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const baseBin = value("--base-bin");
  const headBin = value("--head-bin");
  return {
    base: value("--base") ?? "origin/master",
    baseBin: baseBin === null ? null : resolve(baseBin),
    headBin: headBin === null ? null : resolve(headBin),
    out: resolve(value("--out") ?? join(root, "target", "snap-diff", stamp)),
    maxPercent,
    viewer: argv.includes("--viewer"),
  };
}

function fail(message: string): never {
  console.error(`snap-diff: ${message}`);
  process.exit(2);
}

/** Runs a command, inheriting output; exits with a clear message if it fails. */
function run(command: string, args: readonly string[], cwd: string, env: NodeJS.ProcessEnv = process.env): void {
  const result = spawnSync(command, args, { cwd, env, stdio: "inherit" });
  if (result.error) fail(`couldn't run ${command} (${result.error.message})`);
  if (result.status !== 0) fail(`\`${command} ${args.join(" ")}\` failed in ${cwd} (exit ${result.status ?? "signal"})`);
}

interface Captured {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

function capture(command: string, args: readonly string[]): Captured {
  const result = spawnSync(command, args, { cwd: root, encoding: "utf8" });
  if (result.error) fail(`couldn't run ${command} (${result.error.message})`);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

const exe = process.platform === "win32" ? ".exe" : "";

function buildHead(viewer: boolean): string {
  run("cargo", ["build", "-p", "ghost-tv", ...(viewer ? ["--no-default-features"] : [])], root);
  return join(cargoMetadata().target_directory, "debug", `ghost-tv${exe}`);
}

function buildBase(rev: string): string {
  const commit = capture("git", ["rev-parse", "--verify", `${rev}^{commit}`]);
  if (commit.status !== 0) fail(`${rev} isn't a commit here (git fetch first?)`);
  const dir = join(root, "target", "snap-diff");
  const source = join(dir, "base-src");
  const target = join(dir, "base-target");
  mkdirSync(dir, { recursive: true });
  if (existsSync(source)) run("git", ["worktree", "remove", "--force", source], root);
  run("git", ["worktree", "add", "--detach", source, commit.stdout.trim()], root);
  try {
    run("cargo", ["build", "-p", "ghost-tv"], source, { ...process.env, CARGO_TARGET_DIR: target });
  } finally {
    run("git", ["worktree", "remove", "--force", source], root);
  }
  return join(target, "debug", `ghost-tv${exe}`);
}

function scenes(bin: string): string[] {
  const listed = capture(bin, ["--list-scenes"]);
  if (listed.status !== 0) fail(`${bin} --list-scenes failed: ${listed.stderr.trim()}`);
  return listed.stdout.split(/\r?\n/).map((line) => line.trim()).filter((line) => line !== "");
}

/** The commands that compare two images and read one's size. */
interface ImageMagick {
  readonly compare: readonly string[];
  readonly identify: readonly string[];
}

/** ImageMagick 7 (`magick compare`) or 6 (`compare`, `identify`). */
function imageMagick(): ImageMagick {
  if (capture("magick", ["-version"]).status === 0) return { compare: ["magick", "compare"], identify: ["magick", "identify"] };
  if (capture("compare", ["-version"]).status === 0) return { compare: ["compare"], identify: ["identify"] };
  return fail("ImageMagick isn't installed (it compares the renders): install it (pacman -S imagemagick, apt install imagemagick) and run again");
}

type Outcome =
  | { readonly kind: "compared"; readonly ae: number; readonly percent: number }
  | { readonly kind: "failed"; readonly why: string };

function snap(bin: string, scene: string, png: string): string | null {
  const result = capture(bin, ["--snap", png, "--scene", scene]);
  if (result.status !== 0 || !existsSync(png)) return `exit ${result.status ?? "signal"}: ${result.stderr.trim().split("\n").at(-1) ?? ""}`;
  return null;
}

function compareScene(magick: ImageMagick, base: string, head: string, diff: string): Outcome {
  const [tool = "compare", ...pre] = magick.compare;
  // Exit 0: identical, 1: different, 2: an error (such as different sizes). AE goes to stderr.
  const compared = capture(tool, [...pre, "-metric", "AE", base, head, diff]);
  const ae = Number(/^\s*([0-9.e+]+)/.exec(compared.stderr)?.[1]);
  if (compared.status === 2 || !Number.isFinite(ae)) return { kind: "failed", why: compared.stderr.trim() || "compare failed" };
  const [idTool = "identify", ...idPre] = magick.identify;
  const size = capture(idTool, [...idPre, "-format", "%w %h", head]);
  const [w = 0, h = 0] = size.stdout.trim().split(" ").map(Number);
  if (w * h === 0) return { kind: "failed", why: `couldn't read the size of ${head}` };
  return { kind: "compared", ae, percent: (ae / (w * h)) * 100 };
}

const options = parseOptions(process.argv.slice(2));
const magick = imageMagick();
const headBin = options.headBin ?? buildHead(options.viewer);
const baseBin = options.baseBin ?? buildBase(options.base);
for (const bin of [headBin, baseBin]) if (!existsSync(bin)) fail(`${bin} doesn't exist`);

const baseScenes = scenes(baseBin);
const headScenes = scenes(headBin);
for (const side of ["base", "head", "diff"]) mkdirSync(join(options.out, side), { recursive: true });

let failures = 0;
const onlyIn = (a: readonly string[], b: readonly string[]) => a.filter((scene) => !b.includes(scene));
// The viewer build has no streamer tools, so none of their scenes.
const expectedMissing = (scene: string) => options.viewer && scene.startsWith("stream-");
const skipped = onlyIn(baseScenes, headScenes).filter(expectedMissing);
if (skipped.length > 0) console.log(`  skip  ${skipped.length} stream-* scenes: the viewer build has no streamer tools`);
for (const scene of onlyIn(baseScenes, headScenes).filter((s) => !expectedMissing(s))) {
  console.log(`  FAIL  ${scene}: only in the base build (removed or renamed)`);
  failures += 1;
}
for (const scene of onlyIn(headScenes, baseScenes)) {
  console.log(`  FAIL  ${scene}: only in this build (new: review target/…/head/${scene}.png)`);
  failures += 1;
}

const width = Math.max(...headScenes.map((s) => s.length), 5);
for (const scene of headScenes.filter((s) => baseScenes.includes(s))) {
  const base = join(options.out, "base", `${scene}.png`);
  const head = join(options.out, "head", `${scene}.png`);
  const broken = snap(baseBin, scene, base) ?? snap(headBin, scene, head);
  const outcome: Outcome = broken === null
    ? compareScene(magick, base, head, join(options.out, "diff", `${scene}.png`))
    : { kind: "failed", why: `render failed (${broken})` };
  if (outcome.kind === "failed") {
    console.log(`  FAIL  ${scene.padEnd(width)}  ${outcome.why}`);
    failures += 1;
    continue;
  }
  const over = outcome.percent > options.maxPercent;
  if (over) failures += 1;
  console.log(`  ${over ? "FAIL" : "ok  "}  ${scene.padEnd(width)}  AE ${String(outcome.ae).padStart(8)}  ${outcome.percent.toFixed(3).padStart(7)}%`);
}

console.log(`snap-diff: ${headScenes.length} scenes, ${failures} failed (max ${options.maxPercent}% of pixels); PNGs in ${options.out}`);
process.exit(failures === 0 ? 0 : 1);

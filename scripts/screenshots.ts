/**
 * Renders the README and site screenshots: the headless scenes grid, watch, mini, twitch, palette
 * and settings at 1600x1000 (drawn at 2x, then scaled down), with the openly licensed sample
 * images from scripts/screenshot-images.ts (fetched first; credits: docs/images/CREDITS.md).
 *
 * Usage: node scripts/screenshots.ts [--bin <ghost-tv>] [--out <dir>] [--quality <0-100>]
 *   --bin      a ghost-tv binary to render with instead of building one (cargo build -p ghost-tv).
 *   --out      where the images go (default target/screenshots): <scene>.png (3200x2000, as
 *              drawn), <scene>.webp (1600x1000: docs/images/) and <scene>-1600.webp,
 *              <scene>-800.webp (apps/site/public/images/).
 *   --quality  WebP quality (default 80).
 *
 * Needs ImageMagick (`magick`, or `convert` from version 6) for the WebP files. Exits 1 when a
 * scene fails to render or its images didn't all load in time.
 */
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { cargoMetadata, root } from "./lib/repo.ts";
import { defaultDir, fetchImages } from "./screenshot-images.ts";

const scenes = ["grid", "watch", "mini", "twitch", "palette", "settings"] as const;
/** The README and site show each at most this big; a bigger one is reported. */
const maxBytes = 150 * 1024;

function fail(message: string): never {
  console.error(`screenshots: ${message}`);
  process.exit(1);
}

interface Options {
  readonly bin: string | null;
  readonly out: string;
  readonly quality: number;
}

function parseOptions(argv: readonly string[]): Options {
  const known = new Set(["--bin", "--out", "--quality"]);
  const value = (flag: string): string | null => {
    const at = argv.indexOf(flag);
    if (at === -1) return null;
    const next = argv[at + 1];
    if (next === undefined || next.startsWith("--")) fail(`${flag} needs a value`);
    return next;
  };
  argv.forEach((arg, i) => {
    if (arg.startsWith("--") ? !known.has(arg) : !known.has(argv[i - 1] ?? "")) fail(`unexpected argument ${arg} (see the top of scripts/screenshots.ts)`);
  });
  const quality = Number(value("--quality") ?? "80");
  if (!Number.isInteger(quality) || quality < 0 || quality > 100) fail("--quality takes a whole number from 0 to 100");
  const bin = value("--bin");
  return { bin: bin === null ? null : resolve(bin), out: resolve(value("--out") ?? join(root, "target", "screenshots")), quality };
}

function run(command: string, args: readonly string[], env: NodeJS.ProcessEnv = process.env): string {
  const result = spawnSync(command, args, { cwd: root, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  if (result.error) fail(`couldn't run ${command} (${result.error.message})`);
  if (result.status !== 0) fail(`\`${command} ${args.join(" ")}\` failed (exit ${result.status ?? "signal"}): ${result.stderr.trim().split("\n").slice(-3).join(" / ")}`);
  return result.stderr;
}

/** ImageMagick 7's `magick`, or 6's `convert`. */
function imageMagick(): string {
  for (const tool of ["magick", "convert"]) if (spawnSync(tool, ["-version"]).status === 0) return tool;
  return fail("ImageMagick isn't installed (it writes the WebP files): install it (pacman -S imagemagick, apt install imagemagick) and run again");
}

const options = parseOptions(process.argv.slice(2));
const magick = imageMagick();
const problems = await fetchImages(defaultDir);
if (problems.length > 0) fail(`the sample images aren't all there:\n  ${problems.join("\n  ")}`);

let bin = options.bin;
if (bin === null) {
  const build = spawnSync("cargo", ["build", "-p", "ghost-tv"], { cwd: root, stdio: "inherit" });
  if (build.status !== 0) fail("cargo build -p ghost-tv failed");
  bin = join(cargoMetadata().target_directory, "debug", process.platform === "win32" ? "ghost-tv.exe" : "ghost-tv");
}

mkdirSync(options.out, { recursive: true });
const env = { ...process.env, GHOST_TV_SCENE_IMAGES: defaultDir };
for (const scene of scenes) {
  const png = join(options.out, `${scene}.png`);
  const stderr = run(bin, ["--snap", png, "--scene", scene, "--size", "1600x1000", "--scale", "2", "--settle"], env);
  if (stderr.includes("--settle timed out")) fail(`${scene}: its images didn't all load (is every file in ${defaultDir}?)`);
  const sizes: string[] = [];
  for (const [suffix, width] of [["-1600", 1600], ["-800", 800]] as const) {
    const webp = join(options.out, `${scene}${suffix}.webp`);
    run(magick, [png, "-resize", `${width}x`, "-quality", String(options.quality), "-define", "webp:method=6", webp]);
    const bytes = statSync(webp).size;
    sizes.push(`${width}px ${Math.round(bytes / 1024)} KB${bytes > maxBytes ? " (over 150 KB: try a lower --quality)" : ""}`);
  }
  copyFileSync(join(options.out, `${scene}-1600.webp`), join(options.out, `${scene}.webp`));
  console.log(`  ${scene.padEnd(8)}  ${sizes.join(", ")}`);
}
console.log(`screenshots: ${scenes.length} scenes in ${options.out}`);
console.log("  README: <scene>.webp → docs/images/; site: <scene>-{800,1600}.webp → apps/site/public/images/");

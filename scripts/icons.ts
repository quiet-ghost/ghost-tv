/**
 * Renders the logo to the brand PNGs, the app icon and the site's icons. Run it after changing the
 * logo, the tile or a facing below, and commit what it writes:
 *
 *   assets/brand/{left,right}/logo-1024.png           the logo, transparent, on its 1024 px canvas
 *   assets/brand/{left,right}/tile-{512,64,32,16}.png the logo on the app icon's tile
 *   assets/ghost-tv.png                               the app icon's 1024 px master (APP_FACING)
 *   assets/icons/hicolor/<N>x<N>/apps/ghost-tv.png    N = 16 32 48 64 128 256 512 (Linux icon theme;
 *                                                     the window icon embeds the 256 px one)
 *   assets/ghost-tv.ico                               16 24 32 48 64 128 256, PNG-compressed entries
 *   apps/site/public/favicon.ico                      16 32 48 (APP_FACING, like the app icon)
 *   apps/site/public/favicon-32.png                   32
 *   apps/site/public/apple-touch-icon.png             180, square and opaque (iOS rounds it)
 *   apps/site/public/images/icon-{64,128}.webp        the site's header, footer and 404 logo
 *                                                     (SITE_FACING, transparent, no tile)
 *
 * Sources: `assets/brand/left/logo.svg` (the owner's logo, facing left as drawn) and
 * `assets/brand/right/logo.svg` (the same paths mirrored); see assets/brand/README.md. The tile is a
 * radial gradient from overlay `#2a273f` to base `#191724` with a 112/512 corner radius, and the
 * logo is centred on it at 77.3% of its height. The 16, 24 and 32 px icons use a tighter crop on
 * the head (1.35×), 25% more brightness, 15% more saturation and a light unsharp mask, because the
 * whole figure downscaled that far turns into a dark smudge.
 *
 * Needs ImageMagick 7 (`magick`) with its librsvg SVG delegate on PATH.
 *
 * Usage: node scripts/icons.ts   (or scripts/icons)
 */
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** The repo root (not lib/repo.ts's, so this runs without `npm ci`). */
const root = join(dirname(fileURLToPath(import.meta.url)), "..");

type Facing = "left" | "right";
const FACINGS: ReadonlyArray<Facing> = ["left", "right"];
/**
 * The shipped app icon (hicolor, .ico, window icon) and the favicons: right-facing, the owner's main
 * facing for the logo.
 */
const APP_FACING: Facing = "right";
/** The site's header and footer put the logo left of the wordmark, so it faces right, toward the text. */
const SITE_FACING: Facing = "right";

const MASTER = "assets/ghost-tv.png";
const MASTER_SIZE = 1024;
/** Sizes drawn from the tighter, brighter crop instead of the master. */
const SMALL_SIZES = new Set([16, 24, 32]);
const HICOLOR_SIZES = [16, 32, 48, 64, 128, 256, 512] as const;
const ICO_SIZES = [16, 24, 32, 48, 64, 128, 256] as const;
const FAVICON_SIZES = [16, 32, 48] as const;
const SITE = "apps/site/public";

/** PNG output without the date chunks, so a rerun with no changes writes the same bytes. */
const PNG_OUT = ["-strip", "-define", "png:exclude-chunks=date,time", "PNG32:-"];

function fail(message: string): never {
  console.error(`icons: ${message} Files written so far are partial; rerun before committing.`);
  process.exit(1);
}

function magick(args: ReadonlyArray<string>, what: string, input?: Buffer): Buffer {
  const run = spawnSync("magick", args, { input, maxBuffer: 256 * 1024 * 1024 });
  if (run.error) fail(`couldn't run magick (${run.error.message}); install ImageMagick 7 and rerun.`);
  if (run.status !== 0) fail(`magick failed ${what}: ${run.stderr.toString().trim()}`);
  return run.stdout;
}

const svg = (facing: Facing): string => `assets/brand/${facing}/logo.svg`;

/** A logo rendered and trimmed to its edges at twice the master's scale, with its size in px. */
type Logo = { readonly facing: Facing; readonly png: Buffer; readonly width: number; readonly height: number };

function loadLogo(facing: Facing): Logo {
  const png = magick(
    ["-background", "none", "-density", "192", join(root, svg(facing)), "-trim", "+repage", ...PNG_OUT],
    `rendering ${svg(facing)}`,
  );
  const [width, height] = magick(["png:-", "-format", "%w %h", "info:"], "measuring the logo", png).toString().split(" ").map(Number);
  if (width === undefined || height === undefined || !(width > 0 && height > 0)) fail(`couldn't read the size of the rendered ${svg(facing)}.`);
  return { facing, png, width, height };
}

/**
 * The logo on the tile at 1024 px. `zoom` scales the logo from its default 77.3% of the tile's
 * height; `anchor` is a point in the left-facing logo (fractions of its width and height) placed
 * at `at` on the tile (fractions of its size), both mirrored for the right-facing logo. The
 * tile's shape clips anything that spills past it.
 */
function tile(logo: Logo, zoom: number, anchor: readonly [number, number], at: readonly [number, number], modulate: string): Buffer {
  const s = MASTER_SIZE;
  const mirror = (x: number): number => (logo.facing === "left" ? x : 1 - x);
  const height = Math.round(0.773 * s * zoom);
  const width = Math.round((height * logo.width) / logo.height);
  const x = Math.round(mirror(at[0]) * s - mirror(anchor[0]) * width);
  const y = Math.round(at[1] * s - anchor[1] * height);
  const radius = Math.round((112 / 512) * s);
  return magick(
    [
      "-size", `${s}x${s}`, "xc:black", "-fill", "white", "-draw", `roundrectangle 0,0,${s - 1},${s - 1},${radius},${radius}`,
      "-write", "mpr:shape", "+delete",
      "-size", `${s}x${s}`, "-define", `gradient:center=${s / 2},${Math.round(0.45 * s)}`,
      "-define", `gradient:radii=${Math.round(0.566 * s)},${Math.round(0.566 * s)}`, "radial-gradient:#2a273f-#191724",
      "(", "png:-", "-filter", "Lanczos", "-resize", `${width}x${height}!`, "-modulate", modulate, ")",
      "-geometry", `${x >= 0 ? "+" : ""}${x}${y >= 0 ? "+" : ""}${y}`, "-compose", "over", "-composite",
      "mpr:shape", "-alpha", "off", "-compose", "copy_opacity", "-composite",
      ...PNG_OUT,
    ],
    `drawing the ${logo.facing}-facing tile`,
    logo.png,
  );
}

/**
 * An .ico holding each PNG as is (Windows reads PNG entries at every size since Vista), so the
 * 256 px entry isn't a 256 KB bitmap. Each width/height byte is 0 for 256.
 */
function ico(images: ReadonlyArray<{ size: number; png: Buffer }>): Buffer {
  const header = Buffer.alloc(6 + 16 * images.length);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(images.length, 4);
  let offset = header.length;
  images.forEach(({ size, png }, i) => {
    const entry = 6 + 16 * i;
    header.writeUInt8(size % 256, entry);
    header.writeUInt8(size % 256, entry + 1);
    header.writeUInt8(0, entry + 2);
    header.writeUInt8(0, entry + 3);
    header.writeUInt16LE(1, entry + 4);
    header.writeUInt16LE(32, entry + 6);
    header.writeUInt32LE(png.length, entry + 8);
    header.writeUInt32LE(offset, entry + 12);
    offset += png.length;
  });
  return Buffer.concat([header, ...images.map(({ png }) => png)]);
}

function write(path: string, data: Buffer): void {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), data);
}

/** The tile in one facing: the master, and the tighter, brighter crop for the small sizes. */
type Tiles = { readonly master: Buffer; readonly small: Buffer };

function tiles(logo: Logo): Tiles {
  return {
    master: tile(logo, 1, [0.5, 0.5], [0.5, 0.5], "100,100"),
    small: tile(logo, 1.35, [0.32, 0.36], [0.44, 0.47], "125,115"),
  };
}

/** The tile at `size` px: the tight crop for the small sizes, else the master. */
function render(t: Tiles, size: number): Buffer {
  const fromSmall = SMALL_SIZES.has(size);
  return magick(
    ["png:-", "-filter", "Lanczos", "-resize", `${size}x${size}`, ...(fromSmall ? ["-unsharp", "0x0.6+0.6+0"] : []), ...PNG_OUT],
    `resizing the icon to ${size} px`,
    fromSmall ? t.small : t.master,
  );
}

const byFacing = new Map<Facing, Tiles>();
for (const facing of FACINGS) {
  const t = tiles(loadLogo(facing));
  byFacing.set(facing, t);
  write(
    `assets/brand/${facing}/logo-1024.png`,
    magick(["-background", "none", "-density", "96", join(root, svg(facing)), ...PNG_OUT], `rendering ${svg(facing)} at 1024 px`),
  );
  for (const size of [512, 64, 32, 16]) write(`assets/brand/${facing}/tile-${size}.png`, render(t, size));
}
const app = byFacing.get(APP_FACING) ?? fail(`no ${APP_FACING}-facing tile was drawn.`);
const appMaster = app.master;
const siteLogo = loadLogo(SITE_FACING);

/** The site's logo: transparent, without the tile (which vanishes on the dark theme), centred in a square. */
function webp(size: number): Buffer {
  return magick(
    [
      "png:-", "-filter", "Lanczos", "-resize", `${size}x${size}`, "-background", "none", "-gravity", "center", "-extent", `${size}x${size}`,
      "-strip", "-quality", "90", "-define", "webp:method=6", "webp:-",
    ],
    `writing the ${size} px webp`,
    siteLogo.png,
  );
}

write(MASTER, appMaster);
for (const size of HICOLOR_SIZES) write(`assets/icons/hicolor/${size}x${size}/apps/ghost-tv.png`, render(app, size));
write("assets/ghost-tv.ico", ico(ICO_SIZES.map((size) => ({ size, png: render(app, size) }))));
write(`${SITE}/favicon.ico`, ico(FAVICON_SIZES.map((size) => ({ size, png: render(app, size) }))));
write(`${SITE}/favicon-32.png`, render(app, 32));
write(
  `${SITE}/apple-touch-icon.png`,
  magick(["png:-", "-background", "#191724", "-flatten", "-filter", "Lanczos", "-resize", "180x180", ...PNG_OUT], "writing the apple-touch icon", appMaster),
);
write(`${SITE}/images/icon-64.webp`, webp(64));
write(`${SITE}/images/icon-128.webp`, webp(128));
console.log("icons: wrote assets/brand/{left,right}/*.png, the app icon (assets/ghost-tv.png, assets/icons/hicolor/, assets/ghost-tv.ico) and the site's icons");

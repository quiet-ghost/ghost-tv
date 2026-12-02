/**
 * Fetches mpv's own LGPL libmpv for Windows x64 into target/libmpv-windows/, for running the player
 * on Windows (`cargo run -p mpv-surface --example play -- <file> --libmpv target/libmpv-windows`)
 * and for the Windows CI smoke test. For testing only: never committed or shipped. The app bundles
 * a libmpv built in our CI.
 *
 * The build is the `libmpv-*-x86_64-w64-mingw32-lgpl.zip` asset of mpv's release, which mpv's
 * release notes describe as "LGPL builds ... made with `-Dgpl=false` against the LGPL FFmpeg
 * variant"; its licence (LICENSE.LGPL) is extracted beside the DLL. Not the `-gpl` asset. Pinned
 * by URL and SHA-256; a file already there with the right hash is kept.
 *
 * Usage: node scripts/fetch-libmpv-windows.ts [--out <dir>]
 */
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

/** The repository, from this file's place in it: no dependencies, so it runs before `npm ci`. */
const root = resolve(import.meta.dirname, "..");

const release = {
  version: "v0.42.0",
  url: "https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip",
  sha256: "8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce",
} as const;

/** What's taken from the archive. */
const files = ["libmpv-2.dll", "LICENSE.LGPL"] as const;

export const defaultDir = join(root, "target", "libmpv-windows");

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

/** Unzips `names` from `zip` into `dir`: Windows' own bsdtar (not Git's GNU tar, which can't read
 * zip), else unzip. */
function extract(zip: string, dir: string, names: readonly string[]): void {
  if (process.platform === "win32") {
    const tar = join(process.env["SystemRoot"] ?? "C:\\Windows", "System32", "tar.exe");
    execFileSync(tar, ["-xf", zip, "-C", dir, ...names], { stdio: "inherit" });
  } else {
    execFileSync("unzip", ["-o", "-q", zip, ...names, "-d", dir], { stdio: "inherit" });
  }
}

/** Fetches the build into `dir` unless it's there; returns the problem, or null. */
export async function fetchLibmpv(dir: string): Promise<string | null> {
  mkdirSync(dir, { recursive: true });
  const zip = join(dir, "libmpv.zip");
  if (!(existsSync(zip) && sha256(readFileSync(zip)) === release.sha256)) {
    let response: Response;
    try {
      response = await fetch(release.url);
    } catch (error) {
      return `couldn't download ${release.url} (${error instanceof Error ? error.message : "network error"})`;
    }
    if (!response.ok) return `couldn't download ${release.url} (HTTP ${response.status})`;
    const bytes = new Uint8Array(await response.arrayBuffer());
    const got = sha256(bytes);
    if (got !== release.sha256) return `${release.url} has SHA-256 ${got}, expected ${release.sha256} (changed upstream?)`;
    writeFileSync(`${zip}.part`, bytes);
    renameSync(`${zip}.part`, zip);
  }
  for (const name of files) rmSync(join(dir, name), { force: true });
  try {
    extract(zip, dir, files);
  } catch (error) {
    return `couldn't extract ${files.join(", ")} from ${zip} (${error instanceof Error ? error.message : "unknown error"})`;
  }
  const missing = files.filter((name) => !existsSync(join(dir, name)));
  return missing.length === 0 ? null : `${zip} has no ${missing.join(", ")}`;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === resolve(import.meta.filename)) {
  const argv = process.argv.slice(2);
  const at = argv.indexOf("--out");
  const unknown = argv.find((arg, i) => !(arg === "--out" || (at !== -1 && i === at + 1)));
  if (unknown !== undefined || (at !== -1 && argv[at + 1] === undefined)) {
    console.error("usage: node scripts/fetch-libmpv-windows.ts [--out <dir>]");
    process.exit(2);
  }
  const dir = resolve(at === -1 ? defaultDir : (argv[at + 1] ?? defaultDir));
  const problem = await fetchLibmpv(dir);
  if (problem !== null) {
    console.error(`fetch-libmpv-windows: ${problem}`);
    process.exit(1);
  }
  console.log(`fetch-libmpv-windows: mpv ${release.version} LGPL libmpv-2.dll and LICENSE.LGPL in ${dir}`);
}

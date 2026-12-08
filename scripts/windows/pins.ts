/**
 * The Windows install's pinned downloads (scripts/windows/pins.txt): reading the file, and
 * fetching each into a folder with its SHA-256 checked. A file already there with the right hash
 * is kept.
 *
 * Usage: node scripts/windows/pins.ts [--print-sha] <dir> [name...]
 *   --print-sha  for a pin whose sha256 is `-`: print the line to paste
 */
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

export interface Pin {
  readonly name: string;
  readonly version: string;
  /** Lowercase hex, or `-` while it's being updated. */
  readonly sha256: string;
  readonly url: string;
}

export const PINS = resolve(import.meta.dirname, "pins.txt");

/** The pins in `text`; throws on a line that isn't `name version sha256 url`. */
export function parsePins(text: string, file = "pins.txt"): Pin[] {
  const pins: Pin[] = [];
  text.split(/\r?\n/).forEach((raw, index) => {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) return;
    const [name, version, sha256, url, ...rest] = line.split(/\s+/);
    if (name === undefined || version === undefined || sha256 === undefined || url === undefined || rest.length > 0) {
      throw new Error(`${file}:${index + 1}: expected \`name version sha256 url\``);
    }
    if (sha256 !== "-" && !/^[0-9a-f]{64}$/.test(sha256)) throw new Error(`${file}:${index + 1}: ${sha256} isn't a lowercase SHA-256`);
    if (!url.startsWith("https://")) throw new Error(`${file}:${index + 1}: ${url} isn't an https:// address`);
    if (pins.some((p) => p.name === name)) throw new Error(`${file}:${index + 1}: ${name} is pinned twice`);
    pins.push({ name, version, sha256, url });
  });
  return pins;
}

export function readPins(file = PINS): Pin[] {
  return parsePins(readFileSync(file, "utf8"), file);
}

export function pin(pins: readonly Pin[], name: string): Pin {
  const found = pins.find((p) => p.name === name);
  if (found === undefined) throw new Error(`${name} isn't in pins.txt`);
  return found;
}

/** Where `pin` is saved in `dir`. */
export function pinPath(dir: string, p: Pin): string {
  return join(dir, `${p.name}-${p.version}.${basename(new URL(p.url).pathname)}`);
}

/** The pins the install ships (the rest are build or check tools). */
export const SHIPPED = ["yt-dlp", "streamlink", "qjs", "qjs-license", "bun-license"] as const;

/** The tools the install ships, as `tools\\versions.txt` lists them. */
export const SHIPPED_TOOLS = ["yt-dlp", "streamlink", "qjs"] as const;

/** `tools\\versions.txt`: one `<tool> <version>` line per shipped tool, from the pins, LF endings. */
export function toolVersions(pins: readonly Pin[]): string {
  return SHIPPED_TOOLS.map((name) => `${name} ${pin(pins, name).version}\n`).join("");
}

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

/** Whether a download that got HTTP `status` may succeed if tried again: a server error, a
 * timeout or a rate limit may; a missing or forbidden file won't. */
export function retryable(status: number): boolean {
  return status >= 500 || status === 408 || status === 429;
}

/** `p`'s bytes, with three tries: a runner's connection sometimes drops mid-download. */
async function download(p: Pin): Promise<Uint8Array> {
  for (let attempt = 1; ; attempt++) {
    const got = await fetch(p.url)
      .then(async (response) => (response.ok ? { bytes: new Uint8Array(await response.arrayBuffer()) } : { status: response.status }))
      .catch((error: Error) => ({ error }));
    if ("bytes" in got) return got.bytes;
    if ("status" in got && !retryable(got.status)) {
      throw new Error(`couldn't download ${p.name} from ${p.url} (HTTP ${got.status}); trying again wouldn't help, so check its URL in pins.txt`);
    }
    const why = "status" in got ? `HTTP ${got.status}` : got.error.message;
    if (attempt === 3) throw new Error(`couldn't download ${p.name} from ${p.url} in 3 tries (${why}); nothing was built from it`, { cause: "error" in got ? got.error : undefined });
    console.log(`pins: ${p.name}: try ${attempt} of 3 failed (${why}); trying again`);
    await new Promise((done) => setTimeout(done, attempt * 5000));
  }
}

/** Downloads `p` into `dir` unless it's there; returns its path. Throws on a wrong digest. */
export async function fetchPin(dir: string, p: Pin): Promise<string> {
  mkdirSync(dir, { recursive: true });
  const file = pinPath(dir, p);
  if (p.sha256 !== "-" && existsSync(file) && sha256(readFileSync(file)) === p.sha256) return file;
  console.log(`pins: ${p.name} ${p.version}`);
  const bytes = await download(p);
  const actual = sha256(bytes);
  if (p.sha256 === "-") throw new Error(`${p.name} has no sha256 in pins.txt; its download has ${actual} (check it against upstream's)`);
  if (actual !== p.sha256) {
    throw new Error(`${p.name} ${p.version} from ${p.url} has SHA-256 ${actual}, but pins.txt expects ${p.sha256}. Nothing was kept; check the URL and upstream's checksums before changing the pin.`);
  }
  writeFileSync(`${file}.part`, bytes);
  rmSync(file, { force: true });
  renameSync(`${file}.part`, file);
  return file;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === resolve(import.meta.filename)) {
  const argv = process.argv.slice(2);
  const print = argv[0] === "--print-sha";
  const [dir, ...names] = print ? argv.slice(1) : argv;
  if (dir === undefined) {
    console.error("usage: node scripts/windows/pins.ts [--print-sha] <dir> [name...]");
    process.exit(2);
  }
  try {
    for (const wanted of readPins().filter((each) => names.length === 0 || names.includes(each.name))) {
      if (print && wanted.sha256 === "-") {
        const response = await fetch(wanted.url);
        if (!response.ok) throw new Error(`couldn't download ${wanted.url} (HTTP ${response.status})`);
        console.log(`${wanted.name} ${wanted.version} ${sha256(new Uint8Array(await response.arrayBuffer()))} ${wanted.url}`);
      } else {
        await fetchPin(dir, wanted);
      }
    }
  } catch (error) {
    console.error(`pins: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}

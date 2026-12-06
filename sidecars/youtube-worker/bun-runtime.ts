import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";

/**
 * The Bun runtime a `bun build --compile` for another platform builds in, fetched and checked here
 * instead of by Bun, which checks nothing on its download and trusts its cache. build-exe.ts hands
 * the checked file to Bun with `--compile-executable-path`. Pins: bun-runtime-pins.txt.
 */

export type Outcome<A> = { readonly ok: true; readonly value: A } | { readonly ok: false; readonly problem: string };

const ok = <A>(value: A): Outcome<A> => ({ ok: true, value });
const problem = <A>(text: string): Outcome<A> => ({ ok: false, problem: text });

export interface RuntimePin {
  readonly target: string;
  readonly version: string;
  /** npm's `dist.integrity` of the package's tarball. */
  readonly integrity: string;
  /** The runtime executable's SHA-256, hex. */
  readonly exeSha256: string;
}

export const PINS_FILE = "bun-runtime-pins.txt";
const UPDATE = "To update the pins after checking a new Bun: docs/releasing.md, \"Windows\".";

/** Reads the pins file's lines (`target version integrity exe-sha256`; `#` comments). */
export function parsePins(text: string): Outcome<readonly RuntimePin[]> {
  const pins: RuntimePin[] = [];
  for (const [index, raw] of text.split("\n").entries()) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const [target, version, integrity, exeSha256, ...rest] = line.split(/\s+/u);
    if (target === undefined || version === undefined || integrity === undefined || exeSha256 === undefined || rest.length > 0
      || !/^bun-[a-z0-9-]+$/u.test(target) || !/^\d+\.\d+\.\d+$/u.test(version)
      || !/^sha512-[A-Za-z0-9+/]{86}==$/u.test(integrity) || !/^[0-9a-f]{64}$/u.test(exeSha256)) {
      return problem(`${PINS_FILE} line ${index + 1} isn't \`target version sha512-<base64> <sha256 hex>\`: ${JSON.stringify(line)}.`);
    }
    pins.push({ target, version, integrity, exeSha256 });
  }
  return ok(pins);
}

/** The pin for `target` at `version`, the Bun sidecars/package.json pins. */
export function pinFor(pins: readonly RuntimePin[], target: string, version: string): Outcome<RuntimePin> {
  const pin = pins.find((candidate) => candidate.target === target && candidate.version === version);
  if (pin !== undefined) return ok(pin);
  const others = pins.filter((candidate) => candidate.target === target).map((candidate) => candidate.version);
  if (others.length > 0) {
    return problem(`sidecars/package.json pins Bun ${version}, but ${PINS_FILE} pins the ${target} runtime for Bun ${others.join(", ")} only: `
      + `the two change together. ${UPDATE}`);
  }
  const pinned = [...new Set(pins.map((candidate) => candidate.target))].join(", ");
  return problem(`${PINS_FILE} has no runtime pin for ${target} (it pins ${pinned === "" ? "none" : pinned}), so its runtime can't be checked. `
    + `Build one of those, or add a pin. ${UPDATE}`);
}

/** The npm package of `target`'s runtime: `bun-windows-x64-baseline` is `@oven/bun-windows-x64-baseline`. */
export function tarballUrl(pin: RuntimePin): string {
  return `https://registry.npmjs.org/@oven/${pin.target}/-/${pin.target}-${pin.version}.tgz`;
}

/** The SRI form (`sha512-<base64>`) of `bytes`, as npm writes `dist.integrity`. */
export function integrityOf(bytes: Uint8Array): string {
  return `sha512-${createHash("sha512").update(bytes).digest("base64")}`;
}

export function sha256Of(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function tarField(bytes: Uint8Array, from: number, length: number): string {
  const field = bytes.subarray(from, from + length);
  const end = field.indexOf(0);
  return new TextDecoder().decode(end === -1 ? field : field.subarray(0, end));
}

/** `path` from a pax extended header's records (`<length> <key>=<value>\n`). */
function paxPath(records: string): string | undefined {
  for (const record of records.split("\n")) {
    const match = /^\d+ path=(.*)$/u.exec(record);
    if (match?.[1] !== undefined) return match[1];
  }
  return undefined;
}

/** The regular file `name` in the (uncompressed) tar `archive`, or undefined if it has none. */
export function fileFromTar(archive: Uint8Array, name: string): Outcome<Uint8Array | undefined> {
  let at = 0;
  let longName: string | undefined;
  while (at + 512 <= archive.length) {
    const header = archive.subarray(at, at + 512);
    if (header.every((byte) => byte === 0)) return ok(undefined);
    const sizeField = tarField(header, 124, 12).trim();
    if (!/^[0-7]+$/u.test(sizeField)) return problem(`a tar header at byte ${at} has no octal size (${JSON.stringify(sizeField)})`);
    const size = Number.parseInt(sizeField, 8);
    const start = at + 512;
    if (start + size > archive.length) return problem(`the tar ends inside an entry at byte ${at}`);
    const body = archive.subarray(start, start + size);
    const type = tarField(header, 156, 1);
    const prefix = tarField(header, 345, 155);
    const path = longName ?? (prefix === "" ? tarField(header, 0, 100) : `${prefix}/${tarField(header, 0, 100)}`);
    longName = undefined;
    if (type === "x") longName = paxPath(new TextDecoder().decode(body));
    else if (type === "L") longName = tarField(body, 0, body.length);
    else if ((type === "0" || type === "") && path === name) return ok(body);
    at = start + Math.ceil(size / 512) * 512;
  }
  return ok(undefined);
}

/** Checks a downloaded or cached tarball against the pin, then takes its runtime executable out. */
export function runtimeFromTarball(pin: RuntimePin, tarball: Uint8Array, source: string): Outcome<Uint8Array> {
  const found = integrityOf(tarball);
  if (found !== pin.integrity) {
    return problem(`the ${pin.target} ${pin.version} runtime package from ${source} has integrity ${found}, but ${PINS_FILE} expects ${pin.integrity}.`);
  }
  let archive: Uint8Array;
  try {
    archive = gunzipSync(tarball);
  } catch (error) {
    return problem(`${source} matches its pin but doesn't decompress (${error instanceof Error ? error.message : String(error)}).`);
  }
  const exe = `package/bin/${pin.target.startsWith("bun-windows-") ? "bun.exe" : "bun"}`;
  const entry = fileFromTar(archive, exe);
  if (!entry.ok) return problem(`${source} matches its pin but isn't a readable tar: ${entry.problem}.`);
  if (entry.value === undefined) return problem(`${source} matches its pin but has no ${exe}.`);
  const exeSha256 = sha256Of(entry.value);
  if (exeSha256 !== pin.exeSha256) {
    return problem(`${exe} in ${source} has SHA-256 ${exeSha256}, but ${PINS_FILE} expects ${pin.exeSha256}.`);
  }
  return ok(entry.value);
}

export interface VerifiedRuntime {
  /** The checked executable, for `--compile-executable-path`. */
  readonly path: string;
  /** Deletes the private folder it's in, warning if it can't. */
  readonly dispose: () => void;
}

/**
 * The pinned runtime as a file of its own in a fresh folder under `cacheDir`. The tarball is kept
 * in `cacheDir` so later builds work offline, and checked again on every build: a cached one that
 * doesn't match is discarded (with a warning) and downloaded again.
 */
export async function verifiedRuntime(pin: RuntimePin, cacheDir: string, warn: (message: string) => void): Promise<Outcome<VerifiedRuntime>> {
  mkdirSync(cacheDir, { recursive: true });
  const cached = join(cacheDir, `${pin.target}-${pin.version}.tgz`);
  let exe: Uint8Array | undefined;
  if (existsSync(cached)) {
    const fromCache = runtimeFromTarball(pin, readFileSync(cached), cached);
    if (fromCache.ok) exe = fromCache.value;
    else {
      warn(`discarding the cached runtime: ${fromCache.problem} Downloading it again.`);
      rmSync(cached, { force: true });
    }
  }
  if (exe === undefined) {
    const url = tarballUrl(pin);
    let tarball: Uint8Array;
    try {
      const response = await fetch(url);
      if (!response.ok) return problem(`couldn't download ${url} (HTTP ${response.status}).`);
      tarball = new Uint8Array(await response.arrayBuffer());
    } catch (error) {
      return problem(`couldn't download ${url} (${error instanceof Error ? error.message : String(error)}).`);
    }
    const downloaded = runtimeFromTarball(pin, tarball, url);
    if (!downloaded.ok) return downloaded;
    writeFileSync(`${cached}.part`, tarball);
    renameSync(`${cached}.part`, cached);
    exe = downloaded.value;
  }
  const dir = mkdtempSync(join(cacheDir, `${pin.target}-`));
  const path = join(dir, pin.target.startsWith("bun-windows-") ? "bun.exe" : "bun");
  writeFileSync(path, exe);
  chmodSync(path, 0o755);
  // A virus scanner may still hold the file on Windows; a leftover folder only takes space.
  const dispose = () => {
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
    } catch {
      warn(`couldn't delete ${dir}; it can be deleted by hand.`);
    }
  };
  return ok({ path, dispose });
}

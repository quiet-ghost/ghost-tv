import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { basename, delimiter, join } from "node:path";
import { gunzipSync } from "node:zlib";
import * as Schema from "effect/Schema";

/**
 * The Bun build-exe.ts runs and the runtime it builds in, both checked against
 * bun-runtime-pins.txt. The runtime for another platform is fetched and checked here instead of by
 * Bun, which checks nothing on its download and trusts its cache; build-exe.ts hands the checked
 * file to Bun with `--compile-executable-path`.
 */

/** Why something failed, for what build-exe.ts tells a person to do next. */
export type FailureKind = "network" | "mismatch" | "pin" | "invalid";

export type Outcome<A> =
  | { readonly ok: true; readonly value: A }
  | { readonly ok: false; readonly problem: string; readonly kind: FailureKind };

const ok = <A>(value: A): Outcome<A> => ({ ok: true, value });
const problem = <A>(text: string, kind: FailureKind = "invalid"): Outcome<A> => ({ ok: false, problem: text, kind });

export const PINS_FILE = "bun-runtime-pins.txt";
const UPDATE = "To update the pins after checking a new Bun: docs/releasing.md, \"Windows\".";

/** What a person should do after a failed runtime fetch. */
export function adviceFor(kind: FailureKind): string {
  switch (kind) {
    case "network":
      return "Re-run to try again.";
    case "mismatch":
      return `Either the registry served another file or ${PINS_FILE} is wrong: check both against Bun's release (docs/releasing.md, "Windows") before changing the pin.`;
    case "pin":
      return `The package matches npm's integrity, so the executable's hash in ${PINS_FILE} is likely wrong: check it against Bun's release (docs/releasing.md, "Windows").`;
    case "invalid":
      return `Check the package and ${PINS_FILE} against Bun's release (docs/releasing.md, "Windows").`;
  }
}

/** `packageManager` in sidecars/package.json: `bun@X.Y.Z`, perhaps with a `+<hash>` suffix. */
export const SidecarsPackage = Schema.Struct({
  packageManager: Schema.String.check(Schema.isPattern(/^bun@\d+\.\d+\.\d+(\+[A-Za-z0-9.+/=_-]+)?$/u)),
});

/** The Bun version sidecars/package.json pins, from that file's text. */
export function pinnedBunVersion(packageJson: string): Outcome<string> {
  try {
    const { packageManager } = Schema.decodeUnknownSync(SidecarsPackage)(JSON.parse(packageJson));
    return ok(packageManager.slice("bun@".length).split("+")[0] ?? "");
  } catch (error) {
    return problem(`it has no packageManager "bun@X.Y.Z" (${String(error)})`);
  }
}

export interface RuntimePin {
  readonly target: string;
  readonly version: string;
  /** npm's `dist.integrity` of the package's tarball. */
  readonly integrity: string;
  /** The runtime executable's SHA-256, hex. */
  readonly exeSha256: string;
}

export interface HostPin {
  /** The zip in Bun's GitHub release it comes from, without `.zip`: `bun-linux-x64`. */
  readonly zip: string;
  readonly version: string;
  /** The SHA-256 of the `bun` (`bun.exe`) in it, hex. */
  readonly exeSha256: string;
}

export interface Pins {
  readonly runtimes: readonly RuntimePin[];
  readonly hosts: readonly HostPin[];
}

const NAME = /^bun-[a-z0-9-]+$/u;
const VERSION = /^\d+\.\d+\.\d+$/u;
const INTEGRITY = /^sha512-[A-Za-z0-9+/]{86}==$/u;
const SHA256 = /^[0-9a-f]{64}$/u;

/**
 * Reads the pins file: `runtime <target> <version> <integrity> <exe-sha256>` and
 * `host <zip> <version> <exe-sha256>` lines, `#` comments. A second pin for the same thing is refused.
 */
export function parsePins(text: string): Outcome<Pins> {
  const runtimes: RuntimePin[] = [];
  const hosts: HostPin[] = [];
  const seen = new Map<string, number>();
  for (const [index, raw] of text.split("\n").entries()) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const at = index + 1;
    const [kind, name, version, ...hashes] = line.split(/\s+/u);
    const [first, second, ...rest] = hashes;
    const named = name !== undefined && NAME.test(name) && version !== undefined && VERSION.test(version);
    if (named && kind === "runtime" && first !== undefined && INTEGRITY.test(first) && second !== undefined && SHA256.test(second) && rest.length === 0) {
      runtimes.push({ target: name, version, integrity: first, exeSha256: second });
    } else if (named && kind === "host" && first !== undefined && SHA256.test(first) && second === undefined) {
      hosts.push({ zip: name, version, exeSha256: first });
    } else {
      return problem(`${PINS_FILE} line ${at} is neither \`runtime <target> <version> sha512-<base64> <sha256 hex>\` nor `
        + `\`host <zip> <version> <sha256 hex>\`: ${JSON.stringify(line)}.`);
    }
    const key = `${kind} ${name} ${version}`;
    const earlier = seen.get(key);
    if (earlier !== undefined) return problem(`${PINS_FILE} lines ${earlier} and ${at} both pin ${key}: keep one.`);
    seen.set(key, at);
  }
  return ok({ runtimes, hosts });
}

/** The pin for `target`'s runtime at `version`, the Bun sidecars/package.json pins. */
export function pinFor(pins: Pins, target: string, version: string): Outcome<RuntimePin> {
  const pin = pins.runtimes.find((candidate) => candidate.target === target && candidate.version === version);
  if (pin !== undefined) return ok(pin);
  const others = pins.runtimes.filter((candidate) => candidate.target === target).map((candidate) => candidate.version);
  if (others.length > 0) {
    return problem(`sidecars/package.json pins Bun ${version}, but ${PINS_FILE} pins the ${target} runtime for Bun ${others.join(", ")} only: `
      + `the two change together. ${UPDATE}`);
  }
  const pinned = [...new Set(pins.runtimes.map((candidate) => candidate.target))].join(", ");
  return problem(`${PINS_FILE} has no runtime pin for ${target} (it pins ${pinned === "" ? "none" : pinned}), so its runtime can't be checked. `
    + `Build one of those, or add a pin. ${UPDATE}`);
}

/** The release zips whose Bun can run the build on this platform. */
export function hostZips(platform: NodeJS.Platform, arch: string): readonly string[] {
  if (platform === "linux" && arch === "x64") return ["bun-linux-x64", "bun-linux-x64-baseline"];
  if (platform === "linux" && arch === "arm64") return ["bun-linux-aarch64"];
  if (platform === "win32" && arch === "x64") return ["bun-windows-x64", "bun-windows-x64-baseline"];
  return [];
}

/** Checks the Bun at `path` (SHA-256 `found`) against the host pins for this platform and `version`. */
export function checkHost(pins: Pins, zips: readonly string[], version: string, path: string, found: string): Outcome<HostPin> {
  const install = `Install the official Bun ${version} (from its GitHub release, or with oven-sh/setup-bun), or add a pin after checking that build.`;
  const candidates = pins.hosts.filter((pin) => zips.includes(pin.zip) && pin.version === version);
  if (candidates.length === 0) {
    const others = pins.hosts.filter((pin) => zips.includes(pin.zip)).map((pin) => pin.version);
    const why = others.length > 0
      ? `${PINS_FILE} pins it for Bun ${[...new Set(others)].join(", ")} only, and sidecars/package.json pins ${version}: the two change together.`
      : `${PINS_FILE} pins no Bun that runs the build on this platform (${zips.length === 0 ? "none is known for it" : zips.join(", ")}).`;
    return problem(`the Bun that would run the build (${path}) can't be checked: ${why} ${install} ${UPDATE}`);
  }
  const pin = candidates.find((candidate) => candidate.exeSha256 === found);
  if (pin !== undefined) return ok(pin);
  const expected = candidates.map((candidate) => `${candidate.exeSha256} (${candidate.zip})`).join(" or ");
  return problem(`the Bun that would run the build, ${path}, has SHA-256 ${found}, but ${PINS_FILE} expects ${expected} for Bun ${version}. ${install} ${UPDATE}`);
}

const isBunExecutable = (path: string): boolean => ["bun", "bun.exe"].includes(basename(path).toLowerCase());

/** The first `bun` on `PATH`, as a shell would find it. */
function bunOnPath(): string | undefined {
  const names = process.platform === "win32"
    ? (process.env["PATHEXT"] ?? ".EXE;.CMD;.BAT").split(";").filter((ext) => ext !== "").map((ext) => `bun${ext.toLowerCase()}`)
    : ["bun"];
  for (const dir of (process.env["PATH"] ?? "").split(delimiter)) {
    if (dir === "") continue;
    for (const name of names) {
      const candidate = join(dir, name);
      try {
        if (statSync(candidate).isFile()) return candidate;
      } catch {
        // Not here: the next folder.
      }
    }
  }
  return undefined;
}

/**
 * The Bun executable `bun` on PATH runs: the file itself after symlinks. A version manager's shim
 * (mise's links to `mise`) isn't Bun, so then Bun is asked where it is.
 */
export function hostBunPath(): Outcome<string> {
  const onPath = bunOnPath();
  if (onPath === undefined) return problem("there's no `bun` on PATH.");
  const real = realpathSync(onPath);
  if (isBunExecutable(real)) return ok(real);
  const asked = spawnSync("bun", ["-e", "process.stdout.write(process.execPath)"], { encoding: "utf8" });
  if (asked.error !== undefined || asked.status !== 0) {
    return problem(`\`bun\` on PATH (${onPath}) is ${real}, not a Bun executable, and asking it where Bun is failed (${asked.error?.message ?? asked.stderr.trim()}).`);
  }
  const execPath = realpathSync(asked.stdout.trim());
  if (!isBunExecutable(execPath)) return problem(`\`bun\` on PATH (${onPath}) runs ${execPath}, which isn't named bun.`);
  return ok(execPath);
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

/** Bounds on a bad response: 1.4.5's tarballs are about 55 MiB, their contents about 115 MiB. */
export const MAX_TARBALL_BYTES = 256 * 2 ** 20;
export const MAX_UNPACKED_BYTES = 512 * 2 ** 20;

/**
 * Checks a downloaded or cached tarball against the pin, then takes its runtime executable out.
 * Fails as `mismatch` when the tarball isn't the pinned one, `pin` when it is but its executable
 * isn't (so the executable's pin is wrong).
 */
export function runtimeFromTarball(pin: RuntimePin, tarball: Uint8Array, source: string): Outcome<Uint8Array> {
  const found = integrityOf(tarball);
  if (found !== pin.integrity) {
    return problem(`the ${pin.target} ${pin.version} runtime package from ${source} has integrity ${found}, but ${PINS_FILE} expects ${pin.integrity}.`, "mismatch");
  }
  let archive: Uint8Array;
  try {
    archive = gunzipSync(tarball, { maxOutputLength: MAX_UNPACKED_BYTES });
  } catch (error) {
    return problem(`${source} matches its pin but doesn't decompress within ${MAX_UNPACKED_BYTES / 2 ** 20} MiB (${error instanceof Error ? describe(error) : String(error)}).`);
  }
  const exe = `package/bin/${pin.target.startsWith("bun-windows-") ? "bun.exe" : "bun"}`;
  const entry = fileFromTar(archive, exe);
  if (!entry.ok) return problem(`${source} matches its pin but isn't a readable tar: ${entry.problem}.`);
  if (entry.value === undefined) return problem(`${source} matches its pin but has no ${exe}.`);
  const exeSha256 = sha256Of(entry.value);
  if (exeSha256 !== pin.exeSha256) {
    return problem(`${exe} in ${source} has SHA-256 ${exeSha256}, but ${PINS_FILE} expects ${pin.exeSha256}.`, "pin");
  }
  return ok(entry.value);
}

/** An error's message with its cause's (`getaddrinfo ENOTFOUND …`), which Node's `fetch failed` hides. */
export function describe(error: Error): string {
  const { cause } = error;
  if (cause instanceof AggregateError) {
    // One per address tried: the first few say why.
    const inner = [...new Set(cause.errors.filter((each) => each instanceof Error).map((each) => String(each.message)))];
    const more = inner.length > 2 ? `; and ${inner.length - 2} more` : "";
    return `${error.message}: ${inner.slice(0, 2).join("; ")}${more}`;
  }
  return cause instanceof Error ? `${error.message}: ${cause.message}` : error.message;
}

export type Download = (url: string) => Promise<Response>;

/** The body of `url`, refused past `MAX_TARBALL_BYTES` whatever the response claims. */
async function download(url: string, get: Download): Promise<Outcome<Uint8Array>> {
  let response: Response;
  try {
    response = await get(url);
  } catch (error) {
    return problem(`couldn't download ${url} (${error instanceof Error ? describe(error) : String(error)}).`, "network");
  }
  if (!response.ok) return problem(`couldn't download ${url} (HTTP ${response.status}).`, "network");
  const tooBig = `${url} is larger than ${MAX_TARBALL_BYTES / 2 ** 20} MiB, far more than a Bun runtime package.`;
  if (Number(response.headers.get("content-length") ?? "0") > MAX_TARBALL_BYTES) return problem(tooBig, "mismatch");
  if (response.body === null) return problem(`${url} answered with no body.`, "network");
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.length;
      if (total > MAX_TARBALL_BYTES) {
        await reader.cancel();
        return problem(tooBig, "mismatch");
      }
      chunks.push(value);
    }
  } catch (error) {
    return problem(`couldn't download ${url} (${error instanceof Error ? describe(error) : String(error)}).`, "network");
  }
  return ok(new Uint8Array(Buffer.concat(chunks)));
}

export interface VerifiedRuntime {
  /** The checked executable, for `--compile-executable-path`. */
  readonly path: string;
  /** Deletes the private folder it's in, warning if it can't. */
  readonly dispose: () => void;
}

/**
 * The pinned runtime as a file of its own in a fresh folder under `cacheDir`. The tarball is kept
 * in `cacheDir` so later builds work offline, and checked again on every build. A cached one that
 * isn't the pinned package is discarded (with a warning) and downloaded again; one that is, but
 * whose executable doesn't match, means the pin is wrong: that fails and the cache stays.
 */
export async function verifiedRuntime(pin: RuntimePin, cacheDir: string, warn: (message: string) => void, get: Download = fetch): Promise<Outcome<VerifiedRuntime>> {
  mkdirSync(cacheDir, { recursive: true });
  const cached = join(cacheDir, `${pin.target}-${pin.version}.tgz`);
  let exe: Uint8Array | undefined;
  if (existsSync(cached)) {
    const fromCache = runtimeFromTarball(pin, readFileSync(cached), cached);
    if (fromCache.ok) exe = fromCache.value;
    else if (fromCache.kind === "mismatch") {
      warn(`discarding the cached runtime: ${fromCache.problem} Downloading it again.`);
      rmSync(cached, { force: true });
    } else return fromCache;
  }
  if (exe === undefined) {
    const url = tarballUrl(pin);
    const tarball = await download(url, get);
    if (!tarball.ok) return tarball;
    const downloaded = runtimeFromTarball(pin, tarball.value, url);
    if (!downloaded.ok) return downloaded;
    writeFileSync(`${cached}.part`, tarball.value);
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

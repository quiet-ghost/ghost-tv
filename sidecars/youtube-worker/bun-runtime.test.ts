import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { afterEach, describe, expect, it } from "vitest";
import {
  adviceFor, checkHost, describe as describeError, fileFromTar, hostZips, integrityOf, MAX_TARBALL_BYTES, parsePins, pinFor,
  pinnedBunVersion, runtimeFromTarball, sha256Of, tarballUrl, verifiedRuntime, type Pins, type RuntimePin,
} from "./bun-runtime.ts";

/** A ustar entry: header and body padded to 512-byte blocks. */
function entry(name: string, body: Uint8Array, type = "0"): Uint8Array {
  const header = new Uint8Array(512);
  const put = (at: number, value: string) => { header.set(new TextEncoder().encode(value), at); };
  put(0, name);
  put(100, "0000644\0");
  put(124, `${body.length.toString(8).padStart(11, "0")}\0`);
  put(148, "        ");
  put(156, type);
  put(257, "ustar\0");
  put(263, "00");
  const padded = new Uint8Array(Math.ceil(body.length / 512) * 512);
  padded.set(body);
  return new Uint8Array(Buffer.concat([header, padded]));
}

const tar = (...entries: Uint8Array[]): Uint8Array => new Uint8Array(Buffer.concat([...entries, new Uint8Array(1024)]));
const bytes = (value: string): Uint8Array => new TextEncoder().encode(value);

const RUNTIME = bytes("not really bun.exe");
const TARBALL = gzipSync(tar(entry("package/package.json", bytes("{}")), entry("package/bin/bun.exe", RUNTIME)));
const PIN: RuntimePin = { target: "bun-windows-x64-baseline", version: "1.4.5", integrity: integrityOf(TARBALL), exeSha256: sha256Of(RUNTIME) };
const LINE = `runtime bun-windows-x64-baseline 1.4.5 ${PIN.integrity} ${PIN.exeSha256}`;
const HOST_SHA = "a".repeat(64);
const HOST_LINE = `host bun-linux-x64 1.4.5 ${HOST_SHA}`;
const PINS: Pins = { runtimes: [PIN], hosts: [{ zip: "bun-linux-x64", version: "1.4.5", exeSha256: HOST_SHA }] };
const here = fileURLToPath(new URL(".", import.meta.url));

describe("pins", () => {
  it("reads runtime and host lines, skipping comments and blank lines", () => {
    expect(parsePins(`# comment\n\n${LINE}\n${HOST_LINE}\n`)).toEqual({ ok: true, value: PINS });
  });

  it("refuses a malformed line, naming it", () => {
    const parsed = parsePins(`# comment\nruntime bun-windows-x64-baseline 1.4.5 sha1-abc ${PIN.exeSha256}\n`);
    expect(parsed.ok).toBe(false);
    if (!parsed.ok) expect(parsed.problem).toContain("line 2");
  });

  it("refuses a second pin for the same target and version, naming both lines", () => {
    const other = `runtime bun-windows-x64-baseline 1.4.5 ${PIN.integrity} ${"b".repeat(64)}`;
    expect(parsePins(`${LINE}\n${HOST_LINE}\n${other}\n`)).toEqual({ ok: false, kind: "invalid",
      problem: "bun-runtime-pins.txt lines 1 and 3 both pin runtime bun-windows-x64-baseline 1.4.5: keep one." });
    expect(parsePins(`${HOST_LINE}\n${HOST_LINE}\n`).ok).toBe(false);
    expect(parsePins(`${LINE}\n${LINE.replace("1.4.5", "1.4.6")}\n`).ok).toBe(true);
  });

  it("finds the pin for the target at the Bun version package.json pins", () => {
    expect(pinFor(PINS, "bun-windows-x64-baseline", "1.4.5")).toEqual({ ok: true, value: PIN });
  });

  it("says the Bun version and the pins changed apart", () => {
    const found = pinFor(PINS, "bun-windows-x64-baseline", "1.4.6");
    expect(found.ok).toBe(false);
    if (!found.ok) {
      expect(found.problem).toContain("pins Bun 1.4.6");
      expect(found.problem).toContain("for Bun 1.4.5 only");
      expect(found.problem).toContain("docs/releasing.md");
    }
  });

  it("refuses a target with no pin", () => {
    const found = pinFor(PINS, "bun-darwin-arm64", "1.4.5");
    expect(found.ok).toBe(false);
    if (!found.ok) expect(found.problem).toContain("no runtime pin for bun-darwin-arm64 (it pins bun-windows-x64-baseline)");
  });

  it("downloads the target's own npm package", () => {
    expect(tarballUrl(PIN)).toBe("https://registry.npmjs.org/@oven/bun-windows-x64-baseline/-/bun-windows-x64-baseline-1.4.5.tgz");
  });

  it("reads the Bun version from packageManager, with or without a hash suffix", () => {
    expect(pinnedBunVersion(JSON.stringify({ packageManager: "bun@1.4.5" }))).toEqual({ ok: true, value: "1.4.5" });
    expect(pinnedBunVersion(JSON.stringify({ packageManager: "bun@1.4.5+sha512.0a1b2c" }))).toEqual({ ok: true, value: "1.4.5" });
    expect(pinnedBunVersion(JSON.stringify({ packageManager: "npm@10.0.0" })).ok).toBe(false);
    expect(pinnedBunVersion("not json").ok).toBe(false);
  });

  it("keeps the shipped pins well formed, for the Bun sidecars/package.json pins", () => {
    const pins = parsePins(readFileSync(join(here, "bun-runtime-pins.txt"), "utf8"));
    const version = pinnedBunVersion(readFileSync(join(here, "..", "package.json"), "utf8"));
    expect(pins.ok && version.ok).toBe(true);
    if (pins.ok && version.ok) {
      for (const target of ["bun-windows-x64-baseline", "bun-linux-x64-baseline"]) expect(pinFor(pins.value, target, version.value).ok).toBe(true);
      for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["win32", "x64"]] as const) {
        for (const zip of hostZips(platform, arch)) {
          expect(pins.value.hosts.some((host) => host.zip === zip && host.version === version.value)).toBe(true);
        }
      }
    }
  });
});

describe("the Bun that runs the build", () => {
  const zips = hostZips("linux", "x64");

  it("passes the pinned executable", () => {
    expect(checkHost(PINS, zips, "1.4.5", "/bin/bun", HOST_SHA)).toEqual({ ok: true, value: PINS.hosts[0] });
  });

  it("refuses another executable, saying what was expected and found", () => {
    const checked = checkHost(PINS, zips, "1.4.5", "/bin/bun", "c".repeat(64));
    expect(checked.ok).toBe(false);
    if (!checked.ok) {
      expect(checked.problem).toContain(`/bin/bun, has SHA-256 ${"c".repeat(64)}, but bun-runtime-pins.txt expects ${HOST_SHA} (bun-linux-x64)`);
      expect(checked.problem).toContain("Install the official Bun 1.4.5");
    }
  });

  it("refuses a platform with no host pin", () => {
    const checked = checkHost(PINS, hostZips("darwin", "arm64"), "1.4.5", "/bin/bun", HOST_SHA);
    expect(checked.ok).toBe(false);
    if (!checked.ok) expect(checked.problem).toContain("pins no Bun that runs the build on this platform (none is known for it)");
  });

  it("refuses a host pinned for another version only", () => {
    const checked = checkHost(PINS, zips, "1.4.6", "/bin/bun", HOST_SHA);
    expect(checked.ok).toBe(false);
    if (!checked.ok) expect(checked.problem).toContain("pins it for Bun 1.4.5 only, and sidecars/package.json pins 1.4.6");
  });
});

describe("the runtime's integrity", () => {
  it("matches npm's dist.integrity format", () => {
    // sha512 of "hello", as npm writes it.
    expect(integrityOf(bytes("hello"))).toBe("sha512-m3HSJL1i83hdltRq0+o9czGb+8KJDKra4t/3JRlnPKcjI8PZm6XBHXx6zG4UuMXaDEZjR1wuXDre9G9zvN7AQw==");
  });

  it("takes the runtime out of a tarball that matches its pin", () => {
    const checked = runtimeFromTarball(PIN, TARBALL, "test");
    // gunzip gives a Buffer; compare the bytes.
    expect(checked.ok && new Uint8Array(checked.value)).toEqual(RUNTIME);
  });

  it("refuses a tarball that doesn't match, saying what was expected and found", () => {
    const tampered = gzipSync(tar(entry("package/bin/bun.exe", bytes("something else"))));
    const checked = runtimeFromTarball(PIN, tampered, "the cache");
    expect(checked.ok).toBe(false);
    if (!checked.ok) {
      expect(checked.kind).toBe("mismatch");
      expect(checked.problem).toContain(`from the cache has integrity ${integrityOf(tampered)}`);
      expect(checked.problem).toContain(`expects ${PIN.integrity}`);
    }
  });

  it("blames the pin when the tarball matches but its executable doesn't", () => {
    const checked = runtimeFromTarball({ ...PIN, exeSha256: "0".repeat(64) }, TARBALL, "test");
    expect(checked.ok).toBe(false);
    if (!checked.ok) {
      expect(checked.kind).toBe("pin");
      expect(checked.problem).toContain(`has SHA-256 ${PIN.exeSha256}, but bun-runtime-pins.txt expects ${"0".repeat(64)}`);
    }
  });

  it("refuses a matching tarball with no runtime in it", () => {
    const empty = gzipSync(tar(entry("package/package.json", bytes("{}"))));
    const checked = runtimeFromTarball({ ...PIN, integrity: integrityOf(empty) }, empty, "test");
    expect(checked).toEqual({ ok: false, kind: "invalid", problem: "test matches its pin but has no package/bin/bun.exe." });
  });

  it("advises a re-run only for network failures", () => {
    expect(adviceFor("network")).toContain("Re-run");
    for (const kind of ["mismatch", "pin", "invalid"] as const) expect(adviceFor(kind)).not.toContain("Re-run");
    expect(adviceFor("mismatch")).toContain("registry");
  });

  it("names the cause of a failed fetch", () => {
    const error = new TypeError("fetch failed", { cause: new Error("getaddrinfo ENOTFOUND registry.npmjs.org") });
    expect(describeError(error)).toBe("fetch failed: getaddrinfo ENOTFOUND registry.npmjs.org");
  });

  it("names the first few causes when every address failed", () => {
    const causes = ["a", "b", "b", "c", "d"].map((code) => new Error(`connect ${code}`));
    const error = new TypeError("fetch failed", { cause: new AggregateError(causes) });
    expect(describeError(error)).toBe("fetch failed: connect a; connect b; and 2 more");
  });
});

const cachedFile = (dir: string) => join(dir, "bun-windows-x64-baseline-1.4.5.tgz");

/** A stand-in registry that serves `body` and counts its requests. */
function registry(body: Uint8Array) {
  const served = { count: 0 };
  const get = async (_url: string) => {
    served.count += 1;
    return new Response(body.slice());
  };
  return { served, get };
}

const oversized = async (_url: string) => new Response(new Uint8Array(1), { headers: { "content-length": String(MAX_TARBALL_BYTES + 1) } });

const refused = async (_url: string): Promise<Response> => {
  throw new TypeError("fetch failed", { cause: new Error("connect ECONNREFUSED 127.0.0.1:443") });
};

describe("the cache", () => {
  const dirs: string[] = [];
  afterEach(() => { for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true }); });
  const cacheDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "bun-runtime-test-"));
    dirs.push(dir);
    return dir;
  };

  it("discards a cached tarball that isn't the pinned one and downloads it again", async () => {
    const dir = cacheDir();
    writeFileSync(cachedFile(dir), gzipSync(tar(entry("package/bin/bun.exe", bytes("tampered")))));
    const warnings: string[] = [];
    const { served, get } = registry(TARBALL);
    const runtime = await verifiedRuntime(PIN, dir, (message) => { warnings.push(message); }, get);
    expect(runtime.ok).toBe(true);
    if (runtime.ok) {
      expect(new Uint8Array(readFileSync(runtime.value.path))).toEqual(RUNTIME);
      runtime.value.dispose();
      expect(existsSync(runtime.value.path)).toBe(false);
    }
    expect(served.count).toBe(1);
    expect(warnings.join("\n")).toContain("discarding the cached runtime");
    expect(integrityOf(readFileSync(cachedFile(dir)))).toBe(PIN.integrity);
  });

  it("uses a cached tarball that matches, without downloading", async () => {
    const dir = cacheDir();
    writeFileSync(cachedFile(dir), TARBALL);
    const { served, get } = registry(new Uint8Array());
    const runtime = await verifiedRuntime(PIN, dir, () => undefined, get);
    expect(runtime.ok).toBe(true);
    if (runtime.ok) runtime.value.dispose();
    expect(served.count).toBe(0);
  });

  it("keeps a matching cached tarball and fails when the executable's pin is wrong", async () => {
    const dir = cacheDir();
    writeFileSync(cachedFile(dir), TARBALL);
    const { served, get } = registry(TARBALL);
    const runtime = await verifiedRuntime({ ...PIN, exeSha256: "0".repeat(64) }, dir, () => undefined, get);
    expect(runtime.ok === false && runtime.kind).toBe("pin");
    expect(served.count).toBe(0);
    expect(readFileSync(cachedFile(dir))).toEqual(Buffer.from(TARBALL));
  });

  it("fails as a mismatch when the registry serves another file, and caches nothing", async () => {
    const dir = cacheDir();
    const { get } = registry(gzipSync(tar(entry("package/bin/bun.exe", bytes("other")))));
    const runtime = await verifiedRuntime(PIN, dir, () => undefined, get);
    expect(runtime.ok === false && runtime.kind).toBe("mismatch");
    expect(existsSync(cachedFile(dir))).toBe(false);
  });

  it("refuses a download larger than any runtime package", async () => {
    const dir = cacheDir();
    const runtime = await verifiedRuntime(PIN, dir, () => undefined, oversized);
    expect(runtime.ok === false && runtime.problem).toContain("larger than 256 MiB");
  });

  it("reports a network failure as one, with its cause", async () => {
    const dir = cacheDir();
    const runtime = await verifiedRuntime(PIN, dir, () => undefined, refused);
    expect(runtime).toEqual({ ok: false, kind: "network",
      problem: `couldn't download ${tarballUrl(PIN)} (fetch failed: connect ECONNREFUSED 127.0.0.1:443).` });
  });
});

describe("build-exe.ts", () => {
  it("leaves nothing at the output path when the build fails", () => {
    const dir = mkdtempSync(join(tmpdir(), "build-exe-test-"));
    try {
      const outfile = join(dir, "worker");
      writeFileSync(outfile, "an earlier build");
      writeFileSync(`${outfile}.map`, "{}");
      // No pin for this target, so it fails before Bun or the network.
      const run = spawnSync(process.execPath, [join(here, "build-exe.ts"), "--target", "bun-no-such-target", "--outfile", outfile], { encoding: "utf8" });
      expect(run.status).toBe(1);
      expect(run.stderr).toContain("Nothing was built.");
      expect(existsSync(outfile)).toBe(false);
      expect(existsSync(`${outfile}.map`)).toBe(false);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("tar", () => {
  it("reads a name from a pax header", () => {
    const pax = entry("PaxHeader", bytes("28 path=package/bin/bun.exe\n"), "x");
    expect(fileFromTar(tar(pax, entry("short", RUNTIME)), "package/bin/bun.exe")).toEqual({ ok: true, value: RUNTIME });
  });

  it("finds nothing in an archive without the file", () => {
    expect(fileFromTar(tar(entry("package/README.md", bytes("x"))), "package/bin/bun.exe")).toEqual({ ok: true, value: undefined });
  });

  it("refuses a truncated archive", () => {
    const whole = entry("package/bin/bun.exe", new Uint8Array(2048));
    expect(fileFromTar(whole.subarray(0, 1024), "package/bin/bun.exe").ok).toBe(false);
  });
});

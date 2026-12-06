import { gzipSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { fileFromTar, integrityOf, parsePins, pinFor, runtimeFromTarball, sha256Of, tarballUrl, type RuntimePin } from "./bun-runtime.ts";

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
const LINE = `bun-windows-x64-baseline 1.4.5 ${PIN.integrity} ${PIN.exeSha256}`;

describe("pins", () => {
  it("reads the pins file, skipping comments and blank lines", () => {
    expect(parsePins(`# comment\n\n${LINE}\n`)).toEqual({ ok: true, value: [PIN] });
  });

  it("refuses a malformed line, naming it", () => {
    const parsed = parsePins(`# comment\nbun-windows-x64-baseline 1.4.5 sha1-abc ${PIN.exeSha256}\n`);
    expect(parsed.ok).toBe(false);
    if (!parsed.ok) expect(parsed.problem).toContain("line 2");
  });

  it("finds the pin for the target at the Bun version package.json pins", () => {
    expect(pinFor([PIN], "bun-windows-x64-baseline", "1.4.5")).toEqual({ ok: true, value: PIN });
  });

  it("says the Bun version and the pins changed apart", () => {
    const found = pinFor([PIN], "bun-windows-x64-baseline", "1.4.6");
    expect(found.ok).toBe(false);
    if (!found.ok) {
      expect(found.problem).toContain("pins Bun 1.4.6");
      expect(found.problem).toContain("for Bun 1.4.5 only");
      expect(found.problem).toContain("docs/releasing.md");
    }
  });

  it("refuses a target with no pin", () => {
    const found = pinFor([PIN], "bun-darwin-arm64", "1.4.5");
    expect(found.ok).toBe(false);
    if (!found.ok) expect(found.problem).toContain("no runtime pin for bun-darwin-arm64 (it pins bun-windows-x64-baseline)");
  });

  it("downloads the target's own npm package", () => {
    expect(tarballUrl(PIN)).toBe("https://registry.npmjs.org/@oven/bun-windows-x64-baseline/-/bun-windows-x64-baseline-1.4.5.tgz");
  });

  it("keeps the shipped pins well formed, for the Bun sidecars/package.json pins", async () => {
    const { readFileSync } = await import("node:fs");
    const pins = parsePins(readFileSync(new URL("bun-runtime-pins.txt", import.meta.url), "utf8"));
    const version = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).packageManager.slice("bun@".length);
    expect(pins.ok).toBe(true);
    if (pins.ok) {
      for (const target of ["bun-windows-x64-baseline", "bun-linux-x64-baseline"]) expect(pinFor(pins.value, target, version).ok).toBe(true);
    }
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
      expect(checked.problem).toContain(`from the cache has integrity ${integrityOf(tampered)}`);
      expect(checked.problem).toContain(`expects ${PIN.integrity}`);
    }
  });

  it("refuses a runtime whose own hash doesn't match, though the tarball does", () => {
    const checked = runtimeFromTarball({ ...PIN, exeSha256: "0".repeat(64) }, TARBALL, "test");
    expect(checked.ok).toBe(false);
    if (!checked.ok) expect(checked.problem).toContain(`has SHA-256 ${PIN.exeSha256}, but bun-runtime-pins.txt expects ${"0".repeat(64)}`);
  });

  it("refuses a matching tarball with no runtime in it", () => {
    const empty = gzipSync(tar(entry("package/package.json", bytes("{}"))));
    const checked = runtimeFromTarball({ ...PIN, integrity: integrityOf(empty) }, empty, "test");
    expect(checked).toEqual({ ok: false, problem: "test matches its pin but has no package/bin/bun.exe." });
  });
});

describe("tar", () => {
  it("reads a name from a pax header", () => {
    const pax = entry("PaxHeader", bytes("31 path=package/bin/bun.exe\n"), "x");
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

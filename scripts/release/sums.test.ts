import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const script = resolve(import.meta.dirname, "sums.sh");

/** Runs sums.sh; returns its exit status and output. */
function sums(args: string[], expected?: string) {
  const env = { ...process.env, EXPECTED: expected ?? "" };
  const r = spawnSync("bash", [script, ...args], { encoding: "utf8", env });
  return { status: r.status, out: `${r.stdout}${r.stderr}` };
}

/** A folder with two files, and their sums as a build job writes them. */
function artifact() {
  const dir = mkdtempSync(join(tmpdir(), "sums-test-"));
  writeFileSync(join(dir, "ghost-tv.zip"), "zip");
  writeFileSync(join(dir, "ghost-tv-setup.exe"), "setup");
  const written = sums(["write", join(dir, "ghost-tv.zip"), join(dir, "ghost-tv-setup.exe")]);
  assert.equal(written.status, 0, written.out);
  return { dir, expected: written.out };
}

test("an untouched artifact passes", () => {
  const { dir, expected } = artifact();
  assert.equal(sums(["check", dir], expected).status, 0);
});

test("an added file is refused, at the top, in a folder, or hidden", () => {
  for (const extra of ["z", "sub/z", ".hidden"]) {
    const { dir, expected } = artifact();
    mkdirSync(join(dir, "sub"), { recursive: true });
    writeFileSync(join(dir, extra), "x");
    const r = sums(["check", dir], expected);
    assert.equal(r.status, 1, `${extra}: ${r.out}`);
  }
  const { dir, expected } = artifact();
  mkdirSync(join(dir, "empty"));
  assert.equal(sums(["check", dir], expected).status, 1, "an empty folder");
});

test("a changed file is refused", () => {
  const { dir, expected } = artifact();
  writeFileSync(join(dir, "ghost-tv.zip"), "something else");
  const r = sums(["check", dir], expected);
  assert.equal(r.status, 1);
  assert.match(r.out, /digest differs/);
});

test("no digests means nothing passes", () => {
  const { dir } = artifact();
  const r = sums(["check", dir], "");
  assert.notEqual(r.status, 0);
  assert.match(r.out, /EXPECTED is empty/);
});

test("a name with a space is refused when writing", () => {
  const dir = mkdtempSync(join(tmpdir(), "sums-test-"));
  writeFileSync(join(dir, "ghost tv.zip"), "zip");
  const r = sums(["write", join(dir, "ghost tv.zip")]);
  assert.equal(r.status, 1);
  assert.match(r.out, /white space/);
});
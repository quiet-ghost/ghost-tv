import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createPublicKey, verify } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { newKey, signFile } from "./minisign.ts";

test("a signature verifies with its key, as minisign makes them", () => {
  const key = newKey();
  const data = Buffer.from('{"schema":1,"version":"9.9.9"}');
  const file = signFile(key, data);
  const lines = file.split("\n");
  assert.equal(lines.length, 5);
  assert.match(lines[0] ?? "", /^untrusted comment: /);
  assert.match(lines[2] ?? "", /^trusted comment: /);
  const pub = Buffer.from(key.publicKey, "base64");
  const sig = Buffer.from(lines[1] ?? "", "base64");
  assert.equal(pub.subarray(0, 2).toString(), "Ed");
  assert.equal(sig.subarray(0, 2).toString(), "ED", "prehashed, as ghost-tv requires");
  assert.deepEqual(sig.subarray(2, 10), pub.subarray(2, 10), "the same key id");
  const spki = Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), pub.subarray(10)]);
  const publicKey = createPublicKey({ key: spki, format: "der", type: "spki" });
  const global = Buffer.from(lines[3] ?? "", "base64");
  const trusted = (lines[2] ?? "").slice("trusted comment: ".length);
  assert.ok(verify(null, Buffer.concat([sig.subarray(10), Buffer.from(trusted)]), publicKey, global));
});

const minisign = spawnSync("minisign", ["-v"]).status === 0;

test("the minisign tool accepts it", { skip: !minisign }, () => {
  const dir = mkdtempSync(join(tmpdir(), "ghost-tv-minisign-"));
  try {
    const key = newKey();
    const data = Buffer.from("a feed");
    writeFileSync(join(dir, "stable.json"), data);
    writeFileSync(join(dir, "stable.json.minisig"), signFile(key, data));
    const r = spawnSync("minisign", ["-V", "-P", key.publicKey, "-m", join(dir, "stable.json")], { encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
    writeFileSync(join(dir, "stable.json"), "a changed feed");
    assert.notEqual(spawnSync("minisign", ["-V", "-P", key.publicKey, "-m", join(dir, "stable.json")]).status, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

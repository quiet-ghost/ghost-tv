import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { mismatch, payload } from "./payload.ts";

const sha = (bytes: Uint8Array): Uint8Array => new Uint8Array(createHash("sha256").update(bytes).digest());

/** `stub`, then `zip`, then the trailer, as `ghost-tv-pack setup` writes them. */
function setup(stub: Uint8Array, zip: Uint8Array, digest = sha(zip)): Uint8Array {
  const trailer = new Uint8Array(48);
  trailer.set(digest, 0);
  new DataView(trailer.buffer).setBigUint64(32, BigInt(zip.length), true);
  trailer.set(new TextEncoder().encode("GTVSETUP"), 40);
  return new Uint8Array([...stub, ...zip, ...trailer]);
}

/** A PE32+ header whose certificate table (data directory 4) is `at`, `size` bytes. */
function signedStub(at: number, size: number): Uint8Array {
  const bytes = new Uint8Array(0x200);
  const view = new DataView(bytes.buffer);
  bytes.set([0x4d, 0x5a], 0);
  view.setUint32(0x3c, 0x80, true);
  view.setUint32(0x80, 0x4550, true);
  view.setUint16(0x80 + 20, 112 + 16 * 8, true);
  view.setUint16(0x80 + 24, 0x20b, true);
  view.setUint32(0x80 + 24 + 112 + 4 * 8, at, true);
  view.setUint32(0x80 + 24 + 112 + 4 * 8 + 4, size, true);
  return bytes;
}

const zip = new TextEncoder().encode("PK\u0003\u0004 the update zip");

test("finds the zip after the setup program and checks it's the published one", () => {
  const stub = new TextEncoder().encode("MZ the setup program");
  const file = setup(stub, zip);
  assert.deepEqual(payload(file), { offset: stub.length, length: zip.length, sha256: Buffer.from(sha(zip)).toString("hex") });
  assert.equal(mismatch(file, zip), undefined);
  assert.match(mismatch(file, new TextEncoder().encode("another zip")) ?? "", /isn't the zip/);
});

test("finds the trailer before an Authenticode signature", () => {
  const unsigned = setup(signedStub(0, 0), zip);
  const signature = new Uint8Array(24).fill(7);
  const signed = new Uint8Array([...unsigned, ...signature]);
  new DataView(signed.buffer).setUint32(0x80 + 24 + 112 + 4 * 8, unsigned.length, true);
  new DataView(signed.buffer).setUint32(0x80 + 24 + 112 + 4 * 8 + 4, signature.length, true);
  assert.equal(payload(signed)?.offset, 0x200);
  assert.equal(mismatch(signed, zip), undefined);
});

test("a damaged or missing payload is named", () => {
  assert.equal(payload(new TextEncoder().encode("MZ the uninstaller, no payload, long enough to hold a trailer's worth")), undefined);
  assert.match(mismatch(new TextEncoder().encode("MZ no trailer at all, but more than forty-eight bytes long"), zip) ?? "", /no payload trailer/);
  assert.match(mismatch(setup(new Uint8Array(4), zip, new Uint8Array(32)), zip) ?? "", /but its trailer says/);
  const short = setup(new Uint8Array(0), zip).subarray(4);
  assert.throws(() => payload(short), /more than the/);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { SHIPPED, parsePins, pin, pinPath, readPins, toolVersions, retryable } from "./pins.ts";

const SHA = "a".repeat(64);

test("reads pins, skipping comments and blank lines", () => {
  const pins = parsePins(`# a comment\n\nqjs 0.18.0 ${SHA} https://example.test/v0.18.0/qjs.exe\r\nnext 1 - https://example.test/next.zip\n`);
  assert.deepEqual(pins.map((p) => [p.name, p.version, p.sha256]), [["qjs", "0.18.0", SHA], ["next", "1", "-"]]);
  assert.equal(pinPath("d", pin(pins, "qjs")).replaceAll("\\", "/"), "d/qjs-0.18.0.qjs.exe");
});

test("refuses lines it can't trust", () => {
  assert.throws(() => parsePins(`qjs 0.18.0 ${SHA}`), /expected/);
  assert.throws(() => parsePins(`qjs 0.18.0 ${SHA.toUpperCase()} https://e.test/q`), /lowercase SHA-256/);
  assert.throws(() => parsePins(`qjs 0.18.0 ${SHA} http://e.test/q`), /https/);
  assert.throws(() => parsePins(`qjs 1 ${SHA} https://e.test/a\nqjs 2 ${SHA} https://e.test/b`), /twice/);
  assert.throws(() => pin([], "qjs"), /isn't in pins.txt/);
});

test("the repository's pins parse and name what build.ts needs", () => {
  const pins = readPins();
  for (const name of [...SHIPPED, "mesa"]) assert.ok(pin(pins, name).sha256 !== "-", name);
});

test("versions.txt lists each shipped tool's pinned version, one LF line each", () => {
  const pins = parsePins(`yt-dlp 2026.11.23 ${SHA} https://e.test/y\nstreamlink 8.6.3-1 ${SHA} https://e.test/s\nqjs 0.18.0 ${SHA} https://e.test/q\nqjs-license 0.18.0 ${SHA} https://e.test/l\n`);
  assert.equal(toolVersions(pins), "yt-dlp 2026.11.23\nstreamlink 8.6.3-1\nqjs 0.18.0\n");
  assert.throws(() => toolVersions(pins.filter((p) => p.name !== "qjs")), /qjs/);
});

test("retries only downloads that may succeed next time", () => {
  for (const status of [500, 502, 503, 504, 408, 429]) assert.ok(retryable(status), String(status));
  for (const status of [400, 401, 403, 404, 410]) assert.ok(!retryable(status), String(status));
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { bundledPaths, sortByRoot } from "./source-bundle.ts";

const roots = [
  { label: "this repository", folder: "D:\\a\\ghost-tv\\ghost-tv" },
  { label: "Cargo's crates", folder: "C:\\Users\\runneradmin\\.cargo\\registry\\src" },
];

test("reads the original paths from a bundle's manifest", () => {
  const manifest = JSON.stringify({
    files: {
      "files/D_/a/ghost-tv/ghost-tv/apps/desktop/src/main.rs": { type: "source", path: "D:\\a\\ghost-tv\\ghost-tv\\apps\\desktop\\src\\main.rs" },
      "files/C_/x.rs": { type: "source", path: "C:\\x.rs", headers: {} },
    },
    attributes: { debug_id: "68c5c829-d5d5-4595-b98e-ec6e00660016-1" },
  });
  assert.deepEqual(bundledPaths(manifest), ["D:\\a\\ghost-tv\\ghost-tv\\apps\\desktop\\src\\main.rs", "C:\\x.rs"]);
  assert.throws(() => bundledPaths(JSON.stringify({ files: [] })));
});

test("counts files by root, in any case and with either slash, and names the rest", () => {
  const sorted = sortByRoot([
    "D:\\a\\ghost-tv\\ghost-tv\\apps\\desktop\\src\\main.rs",
    "d:/A/ghost-tv/ghost-tv/crates/x/src/lib.rs",
    "C:\\Users\\runneradmin\\.cargo\\registry\\src\\index.crates.io-1\\serde-1.0.0\\src\\lib.rs",
    "C:\\Users\\runneradmin\\.cargo\\credentials.toml",
    "D:\\a\\ghost-tv\\ghost-tv-other\\x.rs",
  ], roots);
  assert.deepEqual(sorted.counts, [{ label: "this repository", files: 2 }, { label: "Cargo's crates", files: 1 }]);
  assert.deepEqual(sorted.outside, ["C:\\Users\\runneradmin\\.cargo\\credentials.toml", "D:\\a\\ghost-tv\\ghost-tv-other\\x.rs"]);
});

test("a root given with a trailing backslash matches the same files", () => {
  assert.deepEqual(sortByRoot(["D:\\a\\ghost-tv\\ghost-tv\\x.rs"], [{ label: "repo", folder: "D:\\a\\ghost-tv\\ghost-tv\\" }]).counts, [{ label: "repo", files: 1 }]);
});

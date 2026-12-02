import assert from "node:assert/strict";
import { test } from "node:test";
import { hideStream, section } from "./changelog.ts";

const CHANGELOG = `# Changelog

## [0.1.1](https://github.com/quiet-ghost/ghost-tv/compare/v0.1.0...v0.1.1) (2027-01-10)


### Features

* **stream:** giveaways in the new module ([#40](https://example.test/40)) ([abc1234](https://example.test/abc1234))
* **youtube:** chapters on the seek bar ([#41](https://example.test/41)) ([def5678](https://example.test/def5678))


### Bug Fixes

* **stream:** the overlay keeps its position ([#42](https://example.test/42)) ([0123abc](https://example.test/0123abc))
  with a second line of detail


### ⚠ BREAKING CHANGES

* **stream:** the ledger's export format changed

## [0.1.0](https://github.com/quiet-ghost/ghost-tv/compare/v0.0.1...v0.1.0) (2026-12-10)


### Features

* first viewer release
`;

test("hideStream drops stream entries, their continuation lines and the sections they empty", () => {
  const out = hideStream(CHANGELOG);
  assert.doesNotMatch(out, /\*\*stream:\*\*/);
  assert.doesNotMatch(out, /second line of detail/);
  assert.doesNotMatch(out, /### Bug Fixes/);
  assert.doesNotMatch(out, /BREAKING CHANGES/);
  assert.match(out, /### Features\n\n\* \*\*youtube:\*\* chapters on the seek bar/);
  assert.match(out, /## \[0\.1\.0\][^\n]*\n\n\n### Features\n\n\* first viewer release/);
});

test("hideStream keeps text without stream entries as it is", () => {
  const plain = "## [0.1.0](x) (2026-12-10)\n\n\n### Features\n\n* a feature\n";
  assert.equal(hideStream(plain), plain);
});

test("a scope that only starts with stream is kept", () => {
  const notes = "### Features\n\n* **streamlink:** pinned to 8.6.3\n";
  assert.equal(hideStream(notes), notes);
});

test("section returns one version's notes, up to the next version", () => {
  const notes = section(CHANGELOG, "0.1.0");
  assert.ok(notes?.startsWith("## [0.1.0]"));
  assert.match(notes ?? "", /\* first viewer release$/);
  assert.equal(section(CHANGELOG, "9.9.9"), null);
});

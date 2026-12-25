import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";

const here = import.meta.dirname;
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-feed-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
const REPO = "quiet-ghost/ghost-tv";
const file = (name: string) => {
  const path = join(scratch, name);
  writeFileSync(path, name);
  return path;
};
const appimage = file("ghost-tv-x86_64.AppImage");
const zip = file("ghost-tv-windows-x86_64.zip");
const setup = file("ghost-tv-windows-x86_64-setup.exe");
let counter = 0;

function feed(args: readonly string[]) {
  const out = join(scratch, `feed-${counter++}.json`);
  const r = spawnSync(process.execPath, [join(here, "feed.ts"), "--repo", REPO, ...args, "--target", `linux-x86_64=${appimage}`, "--target", `windows-x86_64=${zip}`, "--download", `windows-x86_64=${setup}`, "--out", out], { encoding: "utf8" });
  return { status: r.status, stderr: r.stderr, out: existsSync(out) ? readFileSync(out, "utf8") : null };
}

/** The feed of the three files, as it's written byte for byte. */
function expected(channel: string, tag: string, version: string): string {
  const attached = (path: string) => {
    const name = path.slice(path.lastIndexOf("/") + 1);
    return { url: `https://github.com/${REPO}/releases/download/${tag}/${name}`, size: name.length, sha256: createHash("sha256").update(name).digest("hex") };
  };
  const targets = {
    "linux-x86_64": { ...attached(appimage), rollout_percent: 100, required: false },
    "windows-x86_64": { ...attached(zip), rollout_percent: 100, required: false, download: attached(setup) },
  };
  return `${JSON.stringify({ schema: 1, app: "ghost-tv", channel, version, notes_url: `https://github.com/${REPO}/releases/tag/${tag}`, targets }, null, 2)}\n`;
}

test("the stable feed, with or without --channel stable", () => {
  for (const extra of [[], ["--channel", "stable"]]) {
    const r = feed([...extra, "--tag", "v0.2.0", "--version", "0.2.0"]);
    assert.equal(r.status, 0, r.stderr);
    assert.equal(r.out, expected("stable", "v0.2.0", "0.2.0"));
  }
});

test("a dev build's feed", () => {
  const r = feed(["--channel", "dev", "--tag", "dev-34", "--version", "0.0.0-dev-34"]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.out, expected("dev", "dev-34", "0.0.0-dev-34"));
});

test("neither channel writes the other's builds", () => {
  for (const [args, why] of [
    [["--channel", "dev", "--tag", "dev-34", "--version", "0.2.0"], /isn't a dev channel build/],
    [["--channel", "dev", "--tag", "dev-34", "--version", "0.0.0-dev-34-test"], /isn't a dev channel build/],
    [["--channel", "dev", "--tag", "dev-35", "--version", "0.0.0-dev-34"], /isn't dev-34/],
    [["--channel", "dev", "--tag", "v0.2.0", "--version", "0.0.0-dev-34"], /isn't dev-34/],
    [["--tag", "v0.0.0", "--version", "0.0.0-dev-34"], /a dev build's/],
    [["--tag", "dev-34", "--version", "0.2.0"], /a dev build's/],
    [["--channel", "beta", "--tag", "v0.2.0", "--version", "0.2.0"], /expected stable or dev/],
  ] as const) {
    const r = feed(args);
    assert.equal(r.status, 1, args.join(" "));
    assert.match(r.stderr, why);
    assert.equal(r.out, null);
  }
});

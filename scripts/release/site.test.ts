import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const here = resolve(import.meta.dirname);
const SHA = "a".repeat(64);

/** What a run of site.ts left: its exit status, what it said, and release.json (empty when none). */
interface SiteRun {
  readonly status: number | null;
  readonly stderr: string;
  readonly release: string;
}

/** Runs site.ts on a feed with `targets`. */
function site(targets: Record<string, string>, extra: string[] = []): SiteRun {
  const dir = mkdtempSync(join(tmpdir(), "site-test-"));
  const feed = {
    schema: 1,
    app: "ghost-tv",
    channel: "stable",
    version: "0.1.0",
    notes_url: "https://github.com/quiet-ghost/ghost-tv/releases/tag/v0.1.0",
    targets: Object.fromEntries(Object.entries(targets).map(([t, file]) => [t, { url: `https://github.com/quiet-ghost/ghost-tv/releases/download/v0.1.0/${file}`, size: 4, sha256: SHA, rollout_percent: 100 }])),
  };
  writeFileSync(join(dir, "stable.json"), JSON.stringify(feed));
  writeFileSync(join(dir, "ghost-tv-0.1.0-windows-x86_64-setup.exe"), "setup");
  const args = extra.map((a) => a.replace("<dir>", dir));
  const r = spawnSync(process.execPath, [join(here, "site.ts"), join(dir, "stable.json"), join(dir, "release.json"), ...args], { encoding: "utf8" });
  let release = "";
  try {
    release = readFileSync(join(dir, "release.json"), "utf8");
  } catch {
    release = "";
  }
  return { status: r.status, stderr: r.stderr, release };
}

test("the Windows download is the setup, never the update zip", () => {
  const withSetup = site({ "linux-x86_64": "ghost-tv-0.1.0-x86_64.AppImage", "windows-x86_64": "ghost-tv-0.1.0-windows-x86_64.zip" }, ["--download", "windows-x86_64=<dir>/ghost-tv-0.1.0-windows-x86_64-setup.exe"]);
  assert.equal(withSetup.status, 0, withSetup.stderr);
  assert.match(withSetup.release, /"file": "ghost-tv-0.1.0-windows-x86_64-setup.exe"/);
  assert.doesNotMatch(withSetup.release, /windows-x86_64\.zip/);

  const without = site({ "linux-x86_64": "ghost-tv-0.1.0-x86_64.AppImage", "windows-x86_64": "ghost-tv-0.1.0-windows-x86_64.zip" });
  assert.equal(without.status, 1);
  assert.match(without.stderr, /no --download windows-x86_64/);
  assert.equal(without.release, "", "nothing written");
});

test("a Linux-only release needs no installer", () => {
  const linux = site({ "linux-x86_64": "ghost-tv-0.1.0-x86_64.AppImage" });
  assert.equal(linux.status, 0, linux.stderr);
  assert.match(linux.release, /"platform": "linux"/);
});

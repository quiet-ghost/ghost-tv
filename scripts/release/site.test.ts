import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { type Asset, compareVersions, github, type GithubRelease, NO_RELEASE, type Outcome, serialize, siteRelease, siteReleaseWhenLatest, type Sources } from "./site-data.ts";

const here = resolve(import.meta.dirname);
const root = resolve(here, "../..");
const REPO = "quiet-ghost/ghost-tv";
const APPIMAGE = "ghost-tv-0.1.0-x86_64.AppImage";
const ZIP = "ghost-tv-0.1.0-windows-x86_64.zip";
const SETUP = "ghost-tv-0.1.0-windows-x86_64-setup.exe";

const sha = (body: string) => createHash("sha256").update(body).digest("hex");
const scratch = () => mkdtempSync(join(tmpdir(), "site-test-"));

/** The release's files: what each holds stands in for the real thing. */
const BODIES = { [APPIMAGE]: "appimage", [ZIP]: "zip", [SETUP]: "setup" };
type Name = keyof typeof BODIES;

interface FeedFile {
  readonly url: string;
  readonly size: number;
  readonly sha256: string;
}
interface FeedTarget extends FeedFile {
  readonly rollout_percent: number;
  readonly required: boolean;
  readonly download?: FeedFile;
}

/** A ghost-tv stable feed whose targets are `targets`. */
function feedJson(targets: Readonly<Record<string, FeedTarget>>, version = "0.1.0"): string {
  return JSON.stringify({ schema: 1, app: "ghost-tv", channel: "stable", version, notes_url: `https://github.com/${REPO}/releases/tag/v0.1.0`, targets });
}

const entry = (name: Name): FeedFile => ({ url: `https://github.com/${REPO}/releases/download/v0.1.0/${name}`, size: BODIES[name].length, sha256: sha(BODIES[name]) });
const GOOD_TARGETS = {
  "linux-x86_64": { ...entry(APPIMAGE), rollout_percent: 100, required: false },
  "windows-x86_64": { ...entry(ZIP), rollout_percent: 100, required: false, download: entry(SETUP) },
};

/** A release as GitHub reports it, holding `files` (name to contents). */
function githubRelease(files: ReadonlyMap<string, string>, tag = "v0.1.0"): GithubRelease {
  return { tag, assets: [...files].map(([name, body]) => ({ name, size: body.length, digest: `sha256:${sha(body)}`, url: `fake:${name}` })) };
}

/** Sources standing in for GitHub and minisign: `signed` says whether the signature verifies. */
function fake(release: GithubRelease | null | Outcome<never>, signed = true): Sources {
  const latest = release !== null && "ok" in release ? release : { ok: true as const, value: release };
  return {
    latest: async () => latest,
    download: async (asset: Asset) => ({ ok: true, value: new TextEncoder().encode(FILES.get(asset) ?? "") }),
    verify: async () => (signed ? { ok: true, value: undefined } : { ok: false, error: "its signature doesn't verify with GHOST_TV_UPDATE_PUBKEY or GHOST_TV_UPDATE_PUBKEY_SPARE." }),
  };
}
/** What each fake asset holds, so `fake` can download it. */
const FILES = new WeakMap<Asset, string>();

/** A release holding `feed` (with a signature `fake` judges) and `extra` files. */
function withFeed(feed: string, extra: Readonly<Partial<Record<Name, string>>> = BODIES, tag = "v0.1.0"): GithubRelease {
  const files = new Map([...Object.entries(extra), ["stable.json", feed], ["stable.json.minisig", "sig"]]);
  const release = githubRelease(files, tag);
  for (const asset of release.assets) FILES.set(asset, files.get(asset.name) ?? "");
  return release;
}

const failure = (result: Outcome<unknown>) => (result.ok ? assert.fail(`expected a failure, got ${JSON.stringify(result.value)}`) : result.error);

test("before any release the page gets the committed placeholder, byte for byte", async () => {
  const result = await siteRelease(REPO, fake(null));
  assert.ok(result.ok);
  assert.deepEqual(result.value, NO_RELEASE);
  assert.equal(serialize(result.value), readFileSync(join(root, "apps/site/public/release.json"), "utf8"));
  assert.match(failure(await siteRelease(REPO, fake(null), "0.1.0")), /no published release, but v0\.1\.0 was expected/);
});

test("a good feed gives the AppImage and the Windows setup, never the update zip", async () => {
  const result = await siteRelease(REPO, fake(withFeed(feedJson(GOOD_TARGETS))), "0.1.0");
  assert.ok(result.ok, JSON.stringify(result));
  assert.deepEqual(result.value, {
    version: "0.1.0",
    notes: `https://github.com/${REPO}/releases/tag/v0.1.0`,
    downloads: [
      { platform: "linux", file: APPIMAGE, url: entry(APPIMAGE).url, sha256: sha("appimage"), bytes: 8 },
      { platform: "windows", file: SETUP, url: entry(SETUP).url, sha256: sha("setup"), bytes: 5 },
    ],
  });
});

test("a feed whose signature fails gives nothing", async () => {
  assert.match(failure(await siteRelease(REPO, fake(withFeed(feedJson(GOOD_TARGETS)), false))), /v0\.1\.0's stable\.json: its signature doesn't verify/);
});

test("a release without its feed or signature gives nothing", async () => {
  const release = withFeed(feedJson(GOOD_TARGETS));
  const unsigned = { ...release, assets: release.assets.filter((a) => a.name !== "stable.json.minisig") };
  assert.match(failure(await siteRelease(REPO, fake(unsigned))), /has no stable\.json\.minisig/);
});

test("a feed naming another version than its release's tag gives nothing", async () => {
  assert.match(failure(await siteRelease(REPO, fake(withFeed(feedJson(GOOD_TARGETS, "0.0.9"))))), /v0\.1\.0's stable\.json names version 0\.0\.9/);
  // The latest release isn't the one the release workflow just published.
  assert.match(failure(await siteRelease(REPO, fake(withFeed(feedJson(GOOD_TARGETS))), "0.2.0")), /the latest release is v0\.1\.0, not v0\.2\.0/);
});

test("a missing Windows setup gives nothing", async () => {
  const { download: _, ...zipOnly } = GOOD_TARGETS["windows-x86_64"];
  const noEntry = feedJson({ ...GOOD_TARGETS, "windows-x86_64": zipOnly });
  assert.match(failure(await siteRelease(REPO, fake(withFeed(noEntry)))), /offers windows-x86_64 without its download/);

  const { [SETUP]: __, ...noSetup } = BODIES;
  assert.match(failure(await siteRelease(REPO, fake(withFeed(feedJson(GOOD_TARGETS), noSetup)))), /v0\.1\.0 has no ghost-tv-0\.1\.0-windows-x86_64-setup\.exe/);
});

test("a published file that isn't the one the signed feed names gives nothing", async () => {
  const replaced = withFeed(feedJson(GOOD_TARGETS), { ...BODIES, [SETUP]: "other" });
  assert.match(failure(await siteRelease(REPO, fake(replaced))), /has the digest sha256:\w+ on GitHub; its signed feed says/);
  const longer = withFeed(feedJson(GOOD_TARGETS), { ...BODIES, [SETUP]: "setup!" });
  assert.match(failure(await siteRelease(REPO, fake(longer))), /is 6 bytes; its signed feed says 5/);
  const elsewhere = feedJson({ ...GOOD_TARGETS, "linux-x86_64": { ...GOOD_TARGETS["linux-x86_64"], url: `https://example.com/${APPIMAGE}` } });
  assert.match(failure(await siteRelease(REPO, fake(withFeed(elsewhere)))), /not a file of that release/);
});

test("only a release not yet reported as latest is waited for", async () => {
  const old = withFeed(feedJson(GOOD_TARGETS, "0.0.9"), BODIES, "v0.0.9");
  const fresh = withFeed(feedJson(GOOD_TARGETS));
  let calls = 0;
  const lagging: Sources = { ...fake(fresh), latest: async () => ({ ok: true, value: (calls += 1) < 3 ? old : fresh }) };
  const patience = { tries: 4, delayMs: 0, sleep: async () => undefined };
  const waited = await siteReleaseWhenLatest(REPO, lagging, "0.1.0", patience);
  assert.ok(waited.ok, JSON.stringify(waited));
  assert.equal(calls, 3);

  calls = 0;
  const stale: Sources = { ...fake(old), latest: async () => ((calls += 1), { ok: true, value: old }) };
  assert.match(failure(await siteReleaseWhenLatest(REPO, stale, "0.1.0", patience)), /the latest release is v0\.0\.9, not v0\.1\.0/);
  assert.equal(calls, 4, "gives up after its tries");

  // Right after the first release: no "latest" yet, though the list shows it published.
  calls = 0;
  const firstPublish = { ok: false as const, error: "GitHub reports no latest release yet but lists v0.1.0 as published.", notYet: true as const };
  const catchingUp: Sources = { ...fake(fresh), latest: async () => ((calls += 1) < 2 ? firstPublish : { ok: true, value: fresh }) };
  assert.ok((await siteReleaseWhenLatest(REPO, catchingUp, "0.1.0", patience)).ok);
  assert.equal(calls, 2);
  // Without an expected version that is a plain failure, not waited for.
  calls = 0;
  const neverExpected = await siteReleaseWhenLatest(REPO, { ...fake(fresh), latest: async () => ((calls += 1), firstPublish) }, undefined, patience);
  assert.equal(neverExpected.ok || neverExpected.notYet, undefined);
  assert.equal(calls, 1);

  let verifies = 0;
  const badSignature: Sources = { ...fake(fresh, false), verify: async () => ((verifies += 1), { ok: false, error: "its signature doesn't verify." }) };
  assert.match(failure(await siteReleaseWhenLatest(REPO, badSignature, "0.1.0", patience)), /doesn't verify/);
  assert.equal(verifies, 1, "a bad signature isn't retried");
});

test("an expected release older than the latest isn't waited for: there is nothing to deploy", async () => {
  const newer = withFeed(feedJson(GOOD_TARGETS));
  let calls = 0;
  const sources: Sources = { ...fake(newer), latest: async () => ((calls += 1), { ok: true, value: newer }) };
  const result = await siteReleaseWhenLatest(REPO, sources, "0.0.9", { tries: 4, delayMs: 0, sleep: async () => undefined });
  assert.ok(!result.ok && result.superseded === true && result.notYet === undefined, JSON.stringify(result));
  assert.match(result.error, /v0\.1\.0 is already the latest release, newer than v0\.0\.9; the site builds from it/);
  assert.equal(calls, 1);
  assert.deepEqual([compareVersions("0.10.0", "0.9.9"), compareVersions("1.0.0", "1.0.0"), compareVersions("0.1.0", "0.1.1"), compareVersions("1.0", "1.0.0")], [1, 0, -1, null]);
});

test("GitHub unreachable gives nothing", async () => {
  const down = { ok: false as const, error: "GitHub can't be reached (fetch failed)." };
  assert.equal(failure(await siteRelease(REPO, fake(down))), down.error);
});

// ── The command, against a fake GitHub on loopback, with minisign ─────────────────────────────

/** Ed25519, as the app reads: minisign 2 makes another kind unless asked (`-E`). */
const minisign = spawnSync("minisign", ["-v"]).status === 0;
/** CI's Linux test job installs minisign, so these tests must run there; Windows CI doesn't run them. */
const minisignRequired = process.env["CI"] !== undefined && process.platform !== "win32";
const withMinisign = { skip: !minisign && !minisignRequired && "minisign isn't installed here; CI's Linux test job installs it and runs this" };
const requireMinisign = () => assert.ok(minisign, "minisign isn't installed, and CI must run the real signature check: install it in this job (sudo apt-get install minisign)");
const ed25519 = minisign && spawnSync("minisign", ["-h"], { encoding: "utf8" }).stdout.includes("-E") ? ["-E"] : [];

/** A minisign key pair without a passphrase. */
interface KeyPair {
  /** The public key line. */
  readonly pub: string;
  /** The secret key file. */
  readonly key: string;
}

function keypair(dir: string, name: string): KeyPair {
  const pub = join(dir, `${name}.pub`);
  const key = join(dir, `${name}.key`);
  assert.equal(spawnSync("minisign", ["-G", ...ed25519, "-W", "-p", pub, "-s", key]).status, 0);
  return { pub: readFileSync(pub, "utf8").trim().split("\n").at(-1) ?? "", key };
}

/** A release made as the release workflow makes it: feed.ts's feed, signed with `key`. */
function signedRelease(dir: string, key: string, legacy = false): Map<string, Buffer> {
  for (const [name, body] of Object.entries(BODIES)) writeFileSync(join(dir, name), body);
  const feed = spawnSync(process.execPath, [join(here, "feed.ts"), "--repo", REPO, "--tag", "v0.1.0", "--version", "0.1.0",
    "--target", `linux-x86_64=${join(dir, APPIMAGE)}`, "--target", `windows-x86_64=${join(dir, ZIP)}`,
    "--download", `windows-x86_64=${join(dir, SETUP)}`, "--out", join(dir, "stable.json")], { encoding: "utf8" });
  assert.equal(feed.status, 0, feed.stderr);
  assert.equal(spawnSync("minisign", ["-S", ...(legacy ? ["-l"] : []), "-s", key, "-m", join(dir, "stable.json")]).status, 0);
  return new Map([...Object.keys(BODIES), "stable.json", "stable.json.minisig"].map((name) => [name, readFileSync(join(dir, name))]));
}

interface FakeGithub {
  readonly server: Server;
  readonly api: string;
}

const NOT_FOUND = JSON.stringify({ message: "Not Found" });

/** GitHub's API and downloads for `files` as the latest release (null: no release, one tools prerelease). */
async function fakeGithub(files: Map<string, Buffer> | null): Promise<FakeGithub> {
  const server = createServer((request, response) => {
    // SAFETY: a server listening on TCP reports an AddressInfo.
    const { port } = server.address() as AddressInfo;
    /** Answers with `json`, already serialized. */
    const send = (status: number, json: string) => {
      response.writeHead(status, { "content-type": "application/json" });
      response.end(json);
    };
    const path = request.url ?? "";
    if (path === `/repos/${REPO}/releases/latest`) {
      if (files === null) return send(404, NOT_FOUND);
      const assets = [...files].map(([name, body]) => ({ name, size: body.length, state: "uploaded", digest: `sha256:${createHash("sha256").update(body).digest("hex")}`, browser_download_url: `http://127.0.0.1:${port}/download/${name}` }));
      return send(200, JSON.stringify({ tag_name: "v0.1.0", draft: false, prerelease: false, assets }));
    }
    if (path.startsWith(`/repos/${REPO}/releases?`)) return send(200, JSON.stringify([{ tag_name: "tools-2", draft: false, prerelease: true }]));
    const body = path.startsWith("/download/") ? files?.get(path.slice("/download/".length)) : undefined;
    if (body === undefined) return send(404, NOT_FOUND);
    response.writeHead(200, { "content-type": "application/octet-stream" });
    response.end(body);
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  // SAFETY: as above, listening on TCP.
  return { server, api: `http://127.0.0.1:${(server.address() as AddressInfo).port}` };
}

/** Runs site.ts (asynchronously: the fake GitHub answers from this process). */
interface SiteRun {
  readonly status: number | null;
  readonly stderr: string;
}

function runSite(api: string, out: string, env: Readonly<Record<string, string>>, extra: readonly string[] = []): Promise<SiteRun> {
  return new Promise((done) => {
    const child = spawn(process.execPath, [join(here, "site.ts"), "--repo", REPO, "--out", out, ...extra], { env: { PATH: process.env["PATH"] ?? "", GITHUB_API_URL: api, ...env } });
    let stderr = "";
    child.stderr.setEncoding("utf8").on("data", (chunk: string) => (stderr += chunk));
    child.on("close", (status) => done({ status, stderr }));
  });
}

test("site.ts writes release.json from a signed release, and nothing from a bad one", withMinisign, async () => {
  requireMinisign();
  const dir = scratch();
  const good = keypair(dir, "good");
  const other = keypair(dir, "other");
  const { server, api } = await fakeGithub(signedRelease(dir, good.key));
  try {
    const out = join(dir, "release.json");
    const run = await runSite(api, out, { GHOST_TV_UPDATE_PUBKEY: other.pub, GHOST_TV_UPDATE_PUBKEY_SPARE: good.pub }, ["--expect", "0.1.0"]);
    assert.equal(run.status, 0, run.stderr);
    const written = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(written.version, "0.1.0");
    assert.deepEqual(written.downloads.map((d: { file: string }) => d.file), [APPIMAGE, SETUP]);

    // An older expected version: nothing to deploy, exit 3, nothing written.
    const older = await runSite(api, join(dir, "older.json"), { GHOST_TV_UPDATE_PUBKEY: good.pub }, ["--expect", "0.0.9"]);
    assert.equal(older.status, 3);
    assert.equal(existsSync(join(dir, "older.json")), false);

    // The variable may hold the whole .pub file, comment line and all.
    const whole = await runSite(api, join(dir, "whole.json"), { GHOST_TV_UPDATE_PUBKEY: readFileSync(join(dir, "good.pub"), "utf8") });
    assert.equal(whole.status, 0, whole.stderr);

    const kept = join(dir, "kept.json");
    writeFileSync(kept, "as it was");
    const refused = await runSite(api, kept, { GHOST_TV_UPDATE_PUBKEY: other.pub });
    assert.equal(refused.status, 1);
    assert.match(refused.stderr, /doesn't verify with GHOST_TV_UPDATE_PUBKEY.*was not written, so this run deploys nothing/);
    assert.equal(readFileSync(kept, "utf8"), "as it was");

    const keyless = await runSite(api, join(dir, "keyless.json"), {});
    assert.equal(keyless.status, 1);
    assert.match(keyless.stderr, /GHOST_TV_UPDATE_PUBKEY .* aren't set/);
  } finally {
    server.close();
  }
});

test("site.ts refuses a feed signed in minisign's legacy mode, as the app does", withMinisign, async () => {
  requireMinisign();
  const dir = scratch();
  const pair = keypair(dir, "legacy");
  const { server, api } = await fakeGithub(signedRelease(dir, pair.key, true));
  try {
    const run = await runSite(api, join(dir, "release.json"), { GHOST_TV_UPDATE_PUBKEY: pair.pub });
    assert.equal(run.status, 1);
    assert.match(run.stderr, /signed in minisign's legacy mode \(-l\), which the app refuses/);
    assert.equal(existsSync(join(dir, "release.json")), false);
    // minisign itself refuses it with -H, which the check relies on past the algorithm bytes.
    const direct = spawnSync("minisign", ["-V", "-H", "-q", "-P", pair.pub, "-m", join(dir, "stable.json")], { encoding: "utf8" });
    assert.notEqual(direct.status, 0);
  } finally {
    server.close();
  }
});

test("an asset larger than a feed is refused without reading it whole", async () => {
  const big = Buffer.alloc(3 * 1024 * 1024, 120);
  const server = createServer((request, response) => {
    if (request.url === "/sized") response.writeHead(200, { "content-length": String(big.length) });
    else response.writeHead(200);
    response.end(big);
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  try {
    // SAFETY: listening on TCP.
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const sources = github({ api: base, repo: REPO, token: undefined, keys: [] });
    for (const path of ["/sized", "/chunked"]) {
      const result = await sources.download({ name: "stable.json", size: 100, digest: null, url: `${base}${path}` });
      assert.match(failure(result), /larger than 1048576 bytes/, path);
    }
    assert.match(failure(await sources.download({ name: "stable.json", size: big.length, digest: null, url: `${base}/sized` })), /larger than/);
  } finally {
    server.close();
  }
});

test("a published release GitHub doesn't report as latest yet is \"not yet\", never \"no release\"", async () => {
  const server = createServer((request, response) => {
    const listing = (request.url ?? "").startsWith(`/repos/${REPO}/releases?`);
    response.writeHead(listing ? 200 : 404, { "content-type": "application/json" });
    response.end(listing ? JSON.stringify([{ tag_name: "v0.1.0", draft: false, prerelease: false }]) : NOT_FOUND);
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  try {
    // SAFETY: listening on TCP.
    const sources = github({ api: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, repo: REPO, token: undefined, keys: [] });
    const latest = await sources.latest();
    assert.ok(!latest.ok && latest.notYet === true, JSON.stringify(latest));
    assert.match(latest.error, /lists v0\.1\.0 as published/);
    const unexpected = await siteRelease(REPO, sources);
    assert.ok(!unexpected.ok && unexpected.notYet === undefined, JSON.stringify(unexpected));
  } finally {
    server.close();
  }
});

test("site.ts writes the placeholder before any release, without keys", async () => {
  const dir = scratch();
  const { server, api } = await fakeGithub(null);
  try {
    const out = join(dir, "release.json");
    const run = await runSite(api, out, {});
    assert.equal(run.status, 0, run.stderr);
    assert.equal(readFileSync(out, "utf8"), readFileSync(join(root, "apps/site/public/release.json"), "utf8"));
  } finally {
    server.close();
  }
});

test("site.ts writes nothing when GitHub can't be reached", async () => {
  const dir = scratch();
  const { server, api } = await fakeGithub(null);
  await new Promise((done) => server.close(done));
  const out = join(dir, "release.json");
  const run = await runSite(api, out, {});
  assert.equal(run.status, 1);
  assert.match(run.stderr, /GitHub can't be reached/);
  assert.equal(existsSync(out), false);
});

test("feed.ts signs the Windows setup into the feed, and refuses Windows without it", () => {
  const dir = scratch();
  for (const [name, body] of Object.entries(BODIES)) writeFileSync(join(dir, name), body);
  const feed = (extra: string[]) => spawnSync(process.execPath, [join(here, "feed.ts"), "--repo", REPO, "--tag", "v0.1.0", "--version", "0.1.0",
    "--target", `windows-x86_64=${join(dir, ZIP)}`, ...extra, "--out", join(dir, "stable.json")], { encoding: "utf8" });
  const without = feed([]);
  assert.equal(without.status, 1);
  assert.match(without.stderr, /needs --download windows-x86_64/);
  const withSetup = feed(["--download", `windows-x86_64=${join(dir, SETUP)}`]);
  assert.equal(withSetup.status, 0, withSetup.stderr);
  const written = JSON.parse(readFileSync(join(dir, "stable.json"), "utf8"));
  assert.deepEqual(written.targets["windows-x86_64"].download, entry(SETUP));
  assert.equal(written.targets["windows-x86_64"].url, entry(ZIP).url);
});

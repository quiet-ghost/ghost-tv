import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { MAX_RESULTS_BYTES, type Read, decide, parseResults, stalled } from "./smoke-result.ts";
import { cell, runTool, table } from "./smoke.ts";

const here = import.meta.dirname;
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-publish-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
const has = (tool: string) => spawnSync("sh", ["-c", `command -v ${tool}`]).status === 0;
const sha = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex");
const REPO = "quiet-ghost/ghost-tv";
const RELEASES = `https://github.com/${REPO}/releases/download/`;

// ── A stub `gh`: GitHub's releases kept in a JSON file ─────────────────────────────────────────
//
// Drafts have no tag until published; a published release is immutable when the repository
// setting is on (its assets can't change, its tag can't be deleted while it exists); digests are
// computed from the bytes stored, unless a test overrides one.

const STUB = String.raw`#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path"), crypto = require("node:crypto");
const dir = process.env.GH_STUB, file = path.join(dir, "state.json");
const args = process.argv.slice(2);
fs.appendFileSync(path.join(dir, "calls.log"), args.join(" ") + "\n");
const s = JSON.parse(fs.readFileSync(file, "utf8"));
const save = () => fs.writeFileSync(file, JSON.stringify(s));
const die = (message) => { process.stderr.write("gh: " + message + "\n"); process.exit(1); };
const bytes = (r, name) => path.join(dir, "assets", String(r.id), name);
const view = (r) => ({ id: r.id, tag_name: r.tag_name, draft: r.draft, prerelease: r.prerelease, immutable: r.immutable,
  assets: r.assets.map((a) => ({ id: a.id, name: a.name, state: a.state,
    digest: a.digest ?? "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(bytes(r, a.name))).digest("hex") })) });
const out = (v) => process.stdout.write(JSON.stringify(v));
const locked = (r) => !r.draft && r.immutable;
if (args[0] === "release" && args[1] === "download") {
  const r = s.releases.find((x) => x.tag_name === args[2] && !x.draft) ?? die("release not found");
  const to = args[args.indexOf("--dir") + 1];
  for (let i = 0; i < args.length; i++) if (args[i] === "--pattern" && r.assets.some((a) => a.name === args[i + 1])) fs.copyFileSync(bytes(r, args[i + 1]), path.join(to, args[i + 1]));
  process.exit(0);
}
if (args[0] !== "api") die("unexpected " + args.join(" "));
let method = "GET", input, endpoint; const fields = {};
for (let i = 1; i < args.length; i++) {
  const a = args[i];
  if (a === "-X" || a === "--method") method = args[++i];
  else if (a === "-H") i++;
  else if (a === "-f" || a === "-F") { const [k, ...v] = args[++i].split("="); const t = v.join("="); fields[k] = a === "-F" && (t === "true" || t === "false") ? t === "true" : t; }
  else if (a === "--input") input = args[++i];
  else if (a === "--paginate") {}
  else endpoint = a;
}
if (method === "GET" && Object.keys(fields).length > 0) method = "POST";
const key = method + " " + endpoint.replace("https://uploads.github.com/", "");
for (const [prefix, message] of Object.entries(s.failures ?? {})) if (key.startsWith(prefix)) die(message);
const R = "repos/${REPO}/";
const route = endpoint.replace("https://uploads.github.com/", "").replace(R, "");
const release = (id) => s.releases.find((r) => r.id === Number(id)) ?? die("Not Found (HTTP 404)");
let m;
if (method === "GET" && route === "contents/latest?ref=tools-list") {
  if (s.pointer === null) die("Not Found (HTTP 404)");
  out({ content: Buffer.from(s.pointer, "latin1").toString("base64") });
} else if (method === "GET" && route === "releases?per_page=100") out(s.releases.map(view));
else if (method === "GET" && route === "releases/latest") { const r = s.releases.find((x) => x.tag_name === s.latest && !x.draft); r ? out(view(r)) : die("Not Found (HTTP 404)"); }
else if (method === "GET" && (m = /^releases\/tags\/(.+)$/.exec(route))) { const r = s.releases.find((x) => x.tag_name === m[1] && !x.draft); r ? out(view(r)) : die("Not Found (HTTP 404)"); }
else if (method === "GET" && (m = /^releases\/(\d+)$/.exec(route))) out(view(release(m[1])));
else if (method === "GET" && route === "git/matching-refs/tags/tools-") out(s.tags.filter((t) => t.startsWith("tools-")).map((t) => ({ ref: "refs/tags/" + t })));
else if (method === "GET" && route === "immutable-releases") { s.setting === "forbidden" ? die("Resource not accessible by integration (HTTP 403)") : out({ enabled: s.setting, enforced_by_owner: false }); }
else if (method === "POST" && route === "releases") {
  const r = { id: s.next++, tag_name: fields.tag_name, draft: fields.draft, prerelease: fields.prerelease, immutable: false, assets: [], target: fields.target_commitish, make_latest: fields.make_latest };
  s.releases.push(r); save(); out(view(r));
} else if (method === "PATCH" && (m = /^releases\/(\d+)$/.exec(route))) {
  const r = release(m[1]);
  if (fields.draft === false && r.draft) { r.draft = false; r.immutable = s.setting === true; if (!s.tags.includes(r.tag_name)) s.tags.push(r.tag_name); if (s.becomesLatest) s.latest = r.tag_name; }
  if (fields.prerelease !== undefined) r.prerelease = fields.prerelease;
  save(); out(view(r));
} else if (method === "POST" && (m = /^releases\/(\d+)\/assets\?name=(.+)$/.exec(route))) {
  const r = release(m[1]);
  if (locked(r)) die("Cannot upload assets to an immutable release (HTTP 422)");
  if (r.assets.some((a) => a.name === m[2])) die("already_exists (HTTP 422)");
  fs.mkdirSync(path.dirname(bytes(r, m[2])), { recursive: true });
  fs.writeFileSync(bytes(r, m[2]), s.corruptUpload ? "not what was sent" : fs.readFileSync(input));
  r.assets.push({ id: s.next++, name: m[2], state: "uploaded" }); save(); out({});
} else if (method === "DELETE" && (m = /^releases\/assets\/(\d+)$/.exec(route))) {
  const r = s.releases.find((x) => x.assets.some((a) => a.id === Number(m[1]))) ?? die("Not Found (HTTP 404)");
  if (locked(r)) die("Cannot delete assets of an immutable release (HTTP 422)");
  r.assets = r.assets.filter((a) => a.id !== Number(m[1])); save();
} else if (method === "DELETE" && (m = /^releases\/(\d+)$/.exec(route))) {
  release(m[1]); s.releases = s.releases.filter((r) => r.id !== Number(m[1])); save();
} else if (method === "DELETE" && (m = /^git\/refs\/tags\/(.+)$/.exec(route))) {
  if (!s.tags.includes(m[1])) die("Reference does not exist (HTTP 422)");
  if (s.releases.some((r) => r.tag_name === m[1] && locked(r))) die("Cannot delete the tag of an immutable release (HTTP 422)");
  s.tags = s.tags.filter((t) => t !== m[1]); save();
} else die("stub gh: unexpected " + key);
`;

const bin = join(scratch, "bin");
mkdirSync(bin);
writeFileSync(join(bin, "gh"), STUB);
chmodSync(join(bin, "gh"), 0o755);

interface Asset {
  readonly name: string;
  readonly body: string;
  readonly state?: string;
  readonly digest?: string;
}

interface Release {
  readonly tag: string;
  readonly draft?: boolean;
  readonly prerelease?: boolean;
  readonly immutable?: boolean;
  readonly assets?: readonly Asset[];
}

interface World {
  readonly dir: string;
  readonly state: () => StubState;
  readonly calls: () => string[];
}

interface StubRelease {
  readonly id: number;
  readonly tag_name: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly immutable: boolean;
  readonly assets: ReadonlyArray<{ readonly id: number; readonly name: string; readonly state: string }>;
  readonly make_latest?: string;
}

interface StubState {
  readonly pointer: string | null;
  readonly releases: readonly StubRelease[];
  readonly tags: readonly string[];
  readonly latest: string | null;
}

/** An asset as the stub keeps it; `digest` overrides the one computed from its bytes. */
interface SeedAsset {
  readonly id: number;
  readonly name: string;
  readonly state: string;
  digest?: string;
}

let counter = 0;

/** A fresh stub GitHub. */
function github(options: { pointer?: string | null; releases?: readonly Release[]; tags?: readonly string[]; latest?: string | null; setting?: boolean | "forbidden"; failures?: Record<string, string>; corruptUpload?: boolean; becomesLatest?: boolean } = {}): World {
  const dir = join(scratch, `gh-${counter++}`);
  mkdirSync(dir, { recursive: true });
  let next = 1;
  const releases = (options.releases ?? []).map((r) => {
    const id = next++;
    const assets = (r.assets ?? []).map((a) => {
      mkdirSync(join(dir, "assets", String(id)), { recursive: true });
      writeFileSync(join(dir, "assets", String(id), a.name), a.body);
      const asset: SeedAsset = { id: next++, name: a.name, state: a.state ?? "uploaded" };
      if (a.digest !== undefined) asset.digest = a.digest;
      return asset;
    });
    return { id, tag_name: r.tag, draft: r.draft ?? false, prerelease: r.prerelease ?? true, immutable: r.immutable ?? false, assets };
  });
  const tags = options.tags ?? releases.filter((r) => !r.draft).map((r) => r.tag_name);
  writeFileSync(join(dir, "state.json"), JSON.stringify({ pointer: options.pointer ?? null, releases, tags, latest: options.latest ?? null, setting: options.setting ?? false, failures: options.failures ?? {}, corruptUpload: options.corruptUpload ?? false, becomesLatest: options.becomesLatest ?? false, next }));
  writeFileSync(join(dir, "calls.log"), "");
  return {
    dir,
    state: () => JSON.parse(readFileSync(join(dir, "state.json"), "utf8")),
    calls: () => readFileSync(join(dir, "calls.log"), "utf8").split("\n").filter((l) => l !== ""),
  };
}

function patch(world: World, edit: { readonly corruptUpload: boolean }): void {
  const file = join(world.dir, "state.json");
  writeFileSync(file, JSON.stringify({ ...JSON.parse(readFileSync(file, "utf8")), ...edit }));
}

interface Ran {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

function run(script: string, args: readonly string[], env: Readonly<Record<string, string>>): Ran {
  const r = spawnSync(join(here, script), args, { encoding: "utf8", env: { ...process.env, PATH: `${bin}:${process.env["PATH"] ?? ""}`, GH_REPO: REPO, GH_TOKEN: "", ...env } });
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

const fresh = (name: string) => {
  const dir = join(scratch, `${name}-${counter++}`);
  mkdirSync(dir, { recursive: true });
  return dir;
};

// ── previous.sh ──────────────────────────────────────────────────────────────────────────────

/** A minisign key pair without a passphrase. */
interface Pair {
  /** The public key line. */
  readonly pub: string;
  /** The secret key file. */
  readonly key: string;
}

/** Ed25519, as the app reads: minisign 2 makes another kind unless asked (`-E`); 0.x has no `-E`. */
const ed25519 = has("minisign") && spawnSync("minisign", ["-h"], { encoding: "utf8" }).stdout.includes("-E") ? ["-E"] : [];

function keypair(name: string): Pair {
  const pub = join(scratch, `${name}.pub`);
  const key = join(scratch, `${name}.key`);
  assert.equal(spawnSync("minisign", ["-G", ...ed25519, "-W", "-p", pub, "-s", key]).status, 0);
  return { pub: readFileSync(pub, "utf8").trim().split("\n").at(-1) ?? "", key };
}

/** A release tools-<sequence> holding a list of `listed` (default: the same) sequence, signed with `key` (null: unsigned). */
function listRelease(sequence: number, key: string | null, listed = sequence): Release {
  const dir = fresh("signed");
  const list = join(dir, "tools.json");
  writeFileSync(list, JSON.stringify({ schema: 1, app: "ghost-tv", kind: "tools", sequence: listed, published: "x", tools: {} }));
  const assets: Asset[] = [{ name: "tools.json", body: readFileSync(list, "utf8") }];
  if (key !== null) {
    assert.equal(spawnSync("minisign", ["-S", "-s", key, "-m", list]).status, 0);
    assets.push({ name: "tools.json.minisig", body: readFileSync(`${list}.minisig`, "utf8") });
  }
  return { tag: `tools-${sequence}`, assets };
}

const read = (dir: string, name: string) => readFileSync(join(dir, name), "utf8").trim();

test("previous.sh: the pointer, then the list it names, verified", { skip: !has("minisign") }, () => {
  const tools = keypair("tools");
  const spare = keypair("tools-spare");
  const update = keypair("update");
  const keys = { PUBKEY: tools.pub, PUBKEY_SPARE: spare.pub };
  const previous = (gh: World, env: Record<string, string>) => {
    const dir = fresh("previous");
    return { dir, r: run("previous.sh", [dir], { GH_STUB: gh.dir, ...keys, ...env }) };
  };

  let { dir, r } = previous(github(), { PUBLISHING: "true" });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual([read(dir, "state"), read(dir, "pointer")], ["none", "0"], "no pointer branch: nothing published yet");

  ({ r } = previous(github({ failures: { "GET repos/quiet-ghost/ghost-tv/contents": "Bad Gateway (HTTP 502)" } }), { PUBLISHING: "false" }));
  assert.equal(r.status, 1, "an outage isn't 'no list'");
  assert.match(r.stderr, /HTTP 502/);

  const good = listRelease(1796472000, tools.key);
  ({ dir, r } = previous(github({ pointer: "1796472000\n", releases: [good] }), { PUBLISHING: "true" }));
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual([read(dir, "state"), read(dir, "pointer")], ["verified", "1796472000"]);
  ({ dir } = previous(github({ pointer: "1796472000", releases: [good] }), { PUBLISHING: "true" }));
  assert.equal(read(dir, "state"), "verified", "without the final newline");

  for (const pointer of ["garbage\n", "1796472000\r\n", "﻿1796472000\n", "1796472000\n\n", "1796472000\0", "01796472000\n", "-1\n", "100000000001\n", `${"1".repeat(40)}\n`, ""]) {
    const gh = github({ pointer, releases: [good] });
    ({ r } = previous(gh, { PUBLISHING: "true" }));
    assert.equal(r.status, 1, `a publishing run stops on ${JSON.stringify(pointer)}`);
    assert.match(r.stderr, /isn't a sequence number/);
    ({ dir, r } = previous(gh, { PUBLISHING: "false" }));
    assert.equal(read(dir, "state"), "unverified", `a dry run goes on as if there were none: ${JSON.stringify(pointer)}`);
    assert.match(r.stdout, /::warning::/);
  }

  for (const [why, gh, pattern] of [
    ["a missing release", github({ pointer: "7\n" }), /tools-7, which isn't a published release/],
    ["a draft only", github({ pointer: "7\n", releases: [{ ...listRelease(7, tools.key), draft: true }] }), /isn't a published release/],
    ["a release without a list", github({ pointer: "7\n", releases: [{ tag: "tools-7" }] }), /has no tools\.json/],
    ["another key", github({ pointer: "7\n", releases: [listRelease(7, update.key)] }), /isn't signed with the tools list key/],
    ["another sequence inside", github({ pointer: "7\n", releases: [listRelease(7, tools.key, 5)] }), /says it is sequence 5/],
  ] as const) {
    ({ r } = previous(gh, { PUBLISHING: "true" }));
    assert.equal(r.status, 1, `${why}: a publishing run stops`);
    assert.match(r.stderr, pattern, why);
    ({ dir, r } = previous(gh, { PUBLISHING: "false" }));
    assert.equal(r.status, 0, why);
    assert.equal(read(dir, "state"), "unverified", why);
    assert.ok(!existsSync(join(dir, "tools.json")), `${why}: not kept`);
  }

  const unsigned = github({ pointer: "7\n", releases: [listRelease(7, null)] });
  for (const publishing of ["true", "false"]) {
    ({ r } = previous(unsigned, { PUBLISHING: publishing }));
    assert.equal(r.status, 1, `a list without a signature stops any run (publishing ${publishing})`);
    assert.match(r.stderr, /no signature/);
  }

  ({ dir } = previous(github({ pointer: "7\n", releases: [listRelease(7, spare.key)] }), { PUBLISHING: "true" }));
  assert.equal(read(dir, "state"), "verified", "signed with the spare tools key");

  const noKeys = github({ pointer: "7\n", releases: [listRelease(7, tools.key)] });
  ({ dir } = previous(noKeys, { PUBLISHING: "false", PUBKEY: "", PUBKEY_SPARE: "" }));
  assert.equal(read(dir, "state"), "unverified", "no public key: a dry run can't trust it");
  ({ r } = previous(noKeys, { PUBLISHING: "true", PUBKEY: "", PUBKEY_SPARE: "" }));
  assert.equal(r.status, 1, "nor can a publishing run");
});

// ── releases.sh ──────────────────────────────────────────────────────────────────────────────

const ZIP = "streamlink-8.6.3-1-linux-x86_64-0a23f2d238da.zip";
const ZIP_BODY = "repack";
const ZIP_SHA = createHash("sha256").update(ZIP_BODY).digest("hex");

/** A verified previous list (as previous.sh leaves it) naming the repack in `tag`. */
function verifiedPrevious(tag: string): string {
  const dir = fresh("verified");
  writeFileSync(join(dir, "state"), "verified\n");
  writeFileSync(join(dir, "tools.json"), JSON.stringify({ sequence: 20, tools: { streamlink: { targets: { "linux-x86_64": { url: `${RELEASES}${tag}/${ZIP}`, sha256: ZIP_SHA } } } } }));
  return dir;
}

test("releases.sh: every tools-* tag, and the previous list's repacks GitHub holds with their digest", () => {
  const out = fresh("releases");
  const gh = github({ releases: [{ tag: "tools-10", assets: [{ name: ZIP, body: ZIP_BODY }] }, { tag: "tools-20" }, { tag: "v0.1.0", prerelease: false }, { tag: "tools-30", draft: true }], tags: ["tools-10", "tools-20", "tools-5", "v0.1.0", "tools-x"] });
  let r = run("releases.sh", [verifiedPrevious("tools-10"), out], { GH_STUB: gh.dir });
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(read(out, "existing.txt").split("\n"), ["tools-10", "tools-20", "tools-30", "tools-5"], "releases, drafts and tags; nothing else");
  assert.deepEqual(JSON.parse(read(out, "reusable.json")), { [ZIP_SHA]: `${RELEASES}tools-10/${ZIP}` });

  for (const [why, assets] of [
    ["another digest", [{ name: ZIP, body: "another file" }]],
    ["half uploaded", [{ name: ZIP, body: ZIP_BODY, state: "starter" }]],
    ["gone", []],
  ] as const) {
    const o = fresh("releases");
    r = run("releases.sh", [verifiedPrevious("tools-10"), o], { GH_STUB: github({ releases: [{ tag: "tools-10", assets }] }).dir });
    assert.equal(r.status, 0, r.stderr);
    assert.deepEqual(JSON.parse(read(o, "reusable.json")), {}, `${why}: uploaded again`);
  }
  const o = fresh("releases");
  r = run("releases.sh", [verifiedPrevious("tools-10"), o], { GH_STUB: github().dir });
  assert.deepEqual(JSON.parse(read(o, "reusable.json")), {}, "a release that isn't there any more");
  r = run("releases.sh", [verifiedPrevious("tools-10"), fresh("releases")], { GH_STUB: github({ failures: { "GET repos/quiet-ghost/ghost-tv/releases": "Bad Gateway (HTTP 502)" } }).dir });
  assert.equal(r.status, 1, "an outage stops the run");
  const unverified = fresh("unverified");
  writeFileSync(join(unverified, "state"), "unverified\n");
  r = run("releases.sh", [unverified, fresh("releases")], { GH_STUB: gh.dir });
  assert.match(r.stdout, /nothing is reused/);
});

// ── check-artifact.sh ────────────────────────────────────────────────────────────────────────

interface Artifact {
  readonly dir: string;
  readonly env: Record<string, string>;
}

/** An artifact as verify leaves it for sequence 30, and verify's outputs for it; `reused`: the
 * Windows repack points at an earlier release instead of being in the artifact. */
function artifact(reused = "tools-20"): Artifact {
  const dir = fresh("artifact");
  writeFileSync(join(dir, ZIP), ZIP_BODY);
  const ytSha = "a".repeat(64);
  const winSha = "b".repeat(64);
  writeFileSync(
    join(dir, "tools.json"),
    JSON.stringify({
      sequence: 30,
      tools: {
        "yt-dlp": { targets: { "linux-x86_64": { url: "https://github.com/yt-dlp/yt-dlp/releases/download/x/y.zip", sha256: ytSha } } },
        streamlink: { targets: { "linux-x86_64": { url: `${RELEASES}tools-30/${ZIP}`, sha256: ZIP_SHA }, "windows-x86_64": { url: `${RELEASES}${reused}/w.zip`, sha256: winSha } } },
      },
    }),
  );
  return { dir, env: { LIST_SHA256: sha(join(dir, "tools.json")), TARGETS: [ytSha, ZIP_SHA, winSha].toSorted().join(" "), ASSETS: `${ZIP}=${ZIP_SHA}`, SEQUENCE: "30", KEEP: "tools-20 tools-30" } };
}

test("check-artifact.sh: every file is what verify made, and nothing else", () => {
  const ok = artifact();
  const r = run("check-artifact.sh", [ok.dir], ok.env);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /Reused: .*tools-20\/w\.zip/);
  assert.match(r.stdout, /Every file matches/);

  const extra = artifact();
  writeFileSync(join(extra.dir, "streamlink-evil.zip"), "x");
  assert.match(run("check-artifact.sh", [extra.dir], extra.env).stdout, /streamlink-evil\.zip isn't a file verify made/);
  const hidden = artifact();
  writeFileSync(join(hidden.dir, ".previous.json"), "{}");
  assert.equal(run("check-artifact.sh", [hidden.dir], hidden.env).status, 1, "a hidden file too");
  const list = artifact();
  writeFileSync(join(list.dir, "tools.json"), readFileSync(join(list.dir, "tools.json"), "utf8").replace("y.zip", "z.zip"));
  assert.match(run("check-artifact.sh", [list.dir], list.env).stdout, /tools\.json isn't the list verify wrote/);
  const zip = artifact();
  writeFileSync(join(zip.dir, ZIP), "another repack");
  assert.match(run("check-artifact.sh", [zip.dir], zip.env).stdout, /isn't the file verify wrote/);
  const names = artifact();
  assert.match(run("check-artifact.sh", [names.dir], { ...names.env, TARGETS: "b".repeat(64) }).stdout, /names other files/);
  const sequence = artifact();
  assert.match(run("check-artifact.sh", [sequence.dir], { ...sequence.env, SEQUENCE: "31" }).stdout, /isn't sequence 31/);
  const notKept = artifact("tools-15");
  assert.match(run("check-artifact.sh", [notKept.dir], notKept.env).stdout, /in a release that isn't kept/);
  const missing = artifact();
  rmSync(join(missing.dir, ZIP));
  assert.match(run("check-artifact.sh", [missing.dir], { ...missing.env, ASSETS: "" }).stdout, /aren't the ones in the artifact/, "a repack in the new release must be in the artifact");
});

// ── publish.sh ───────────────────────────────────────────────────────────────────────────────

/** What publish gets: the checked artifact, signed. */
function signed(): string {
  const { dir } = artifact();
  writeFileSync(join(dir, "tools.json.minisig"), "signature");
  return dir;
}

const publish = (gh: World, dir: string) => run("publish.sh", [dir], { GH_STUB: gh.dir, SEQUENCE: "30", TARGET: "abc123" });
const release30 = (gh: World) => gh.state().releases.filter((r) => r.tag_name === "tools-30");
const assetNames = (r: StubRelease | undefined) => (r?.assets ?? []).map((a) => a.name).toSorted();
const files = [ZIP, "tools.json", "tools.json.minisig"].toSorted();

test("publish.sh: a draft, every upload read back, then published as a prerelease, never latest", () => {
  const gh = github({ latest: "v0.1.0", releases: [{ tag: "v0.1.0", prerelease: false }] });
  const r = publish(gh, signed());
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const [made] = release30(gh);
  assert.deepEqual([made?.draft, made?.prerelease, made?.make_latest], [false, true, "false"]);
  assert.deepEqual(assetNames(made), files);
  assert.ok(gh.state().tags.includes("tools-30"), "tagged when published");
  assert.equal(gh.state().latest, "v0.1.0", "the app's release stays latest");
  const calls = gh.calls();
  const at = (pattern: RegExp) => calls.findIndex((c) => pattern.test(c));
  assert.ok(at(/-X POST repos\/.*\/releases -f tag_name=tools-30.*draft=true/) >= 0, "created as a draft");
  const published = at(/-X PATCH .* -F draft=false/);
  const uploads = calls.flatMap((c, i) => (c.includes("uploads.github.com") ? [i] : []));
  assert.equal(uploads.length, 3);
  assert.ok(uploads.every((i) => i < published), "every upload before publishing");
  assert.ok(calls.slice(uploads.at(-1), published).some((c) => /releases\/\d+$/.test(c)), "digests read back before publishing");
  assert.match(r.stdout, /tools-30 is published, a prerelease, not latest/);
});

test("publish.sh: a digest that doesn't read back leaves a draft, which the next attempt fixes", () => {
  const gh = github({ corruptUpload: true });
  const dir = signed();
  let r = publish(gh, dir);
  assert.equal(r.status, 1);
  assert.match(r.stdout, /stays a draft, nothing was published/);
  assert.equal(release30(gh)[0]?.draft, true);
  assert.ok(!gh.state().tags.includes("tools-30"));
  assert.ok(!gh.calls().some((c) => c.includes("draft=false")), "never published");
  // Run again: the draft is reused, the wrong files replaced.
  patch(gh, { corruptUpload: false });
  r = publish(gh, dir);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /replacing it/);
  assert.equal(release30(gh).length, 1, "one release, not a second draft");
  assert.equal(release30(gh)[0]?.draft, false);
});

test("publish.sh: a draft a failed run left is reused: good files kept, others replaced or removed", () => {
  const dir = signed();
  const gh = github({ releases: [{ tag: "tools-30", draft: true, assets: [{ name: ZIP, body: ZIP_BODY }, { name: "tools.json", body: "an older list" }, { name: "stray.zip", body: "x" }, { name: "tools.json.minisig", body: "signature", state: "starter" }] }] });
  const r = publish(gh, dir);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, new RegExp(`${ZIP.replaceAll(".", "\\.")} is in the draft already`));
  assert.match(r.stdout, /deleting stray\.zip/);
  assert.equal(gh.calls().filter((c) => c.includes("uploads.github.com")).length, 2, "the list and its signature, not the repack");
  assert.deepEqual(assetNames(release30(gh)[0]), files);
});

test("publish.sh: a release already published is only checked, never changed", () => {
  const dir = signed();
  const body = (name: string) => readFileSync(join(dir, name), "utf8");
  const same = github({ setting: true, releases: [{ tag: "tools-30", immutable: true, assets: files.map((name) => ({ name, body: body(name) })) }] });
  let r = publish(same, dir);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /already published with exactly these files/);
  assert.ok(!same.calls().some((c) => /-X (POST|PATCH|DELETE)/.test(c)), "nothing written");
  const other = github({ releases: [{ tag: "tools-30", assets: [{ name: "tools.json", body: "another list" }] }] });
  r = publish(other, dir);
  assert.equal(r.status, 1);
  assert.match(r.stdout, /already published with other files/);
  assert.ok(!other.calls().some((c) => /-X (POST|PATCH|DELETE)/.test(c)), "nothing written");
  const twice = github({ releases: [{ tag: "tools-30", draft: true }, { tag: "tools-30", draft: true }] });
  assert.match(publish(twice, dir).stdout, /there are 2 releases for tools-30/);
});

test("publish.sh: says whether releases are immutable, and stops if one isn't when it should be", () => {
  let gh = github({ setting: true });
  let r = publish(gh, signed());
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /immutable releases are on for the repository; tools-30 is immutable/);
  gh = github({ setting: false });
  assert.match(publish(gh, signed()).stdout, /immutable releases are off .* tools-30 is mutable/);
  gh = github({ setting: "forbidden" });
  r = publish(gh, signed());
  assert.equal(r.status, 0);
  assert.match(r.stdout, /setting isn't readable with this token/);
  gh = github({ becomesLatest: true });
  r = publish(gh, signed());
  assert.equal(r.status, 1);
  assert.match(r.stdout, /tools-30 is marked as the latest release/);
});

// ── pointer.sh (real git, a throwaway bare repository as the remote) ─────────────────────────

const git = (cwd: string, ...args: string[]) => spawnSync("git", args, { cwd, encoding: "utf8", env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" } });

function remote(): string {
  const bare = fresh("remote");
  assert.equal(git(bare, "init", "-q", "--bare", "-b", "master").status, 0);
  const work = fresh("seed");
  git(work, "init", "-q", "-b", "master");
  writeFileSync(join(work, "README.md"), "app\n");
  git(work, "add", "README.md");
  git(work, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "app");
  assert.equal(git(work, "push", "-q", bare, "master").status, 0);
  return bare;
}
const head = (bare: string, ref: string) => git(bare, "rev-parse", "--verify", "-q", ref).stdout.trim();
const pointed = (bare: string) => git(bare, "show", "tools-list:latest").stdout;
const pointer = (bare: string, n: string) => run("pointer.sh", [n], { REMOTE: bare, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" });

test("pointer.sh: one file on its own branch, only forward, never master", { skip: !has("git") }, () => {
  const bare = remote();
  const master = head(bare, "master");
  let r = pointer(bare, "30");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /creating the branch tools-list/);
  assert.equal(pointed(bare), "30\n");
  assert.equal(git(bare, "ls-tree", "--name-only", "tools-list").stdout, "latest\n", "one file");
  assert.equal(git(bare, "rev-list", "--count", "tools-list").stdout.trim(), "1", "its own history");
  r = pointer(bare, "40");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(pointed(bare), "40\n");
  assert.equal(git(bare, "rev-list", "--count", "tools-list").stdout.trim(), "2", "a fast-forward commit");
  r = pointer(bare, "35");
  assert.equal(r.status, 0);
  assert.match(r.stdout, /already at 40/);
  assert.equal(pointed(bare), "40\n", "never backwards");
  assert.match(pointer(bare, "40").stdout, /already at 40/, "a re-run changes nothing");
  assert.equal(head(bare, "master"), master, "master untouched");
  assert.equal(pointer(bare, "tools-1").status, 1);
});

test("pointer.sh: a refused push fails clearly", { skip: !has("git") }, () => {
  const bare = remote();
  writeFileSync(join(bare, "hooks", "pre-receive"), "#!/bin/sh\necho 'refused by a ruleset' >&2\nexit 1\n");
  chmodSync(join(bare, "hooks", "pre-receive"), 0o755);
  const r = pointer(bare, "30");
  assert.equal(r.status, 1);
  assert.match(r.stdout, /::error::pointer: the push to tools-list was refused.*run this job again/);
  assert.equal(head(bare, "tools-list"), "", "nothing moved");
});

test("pointer.sh: the token reaches git only through its environment", () => {
  const dir = fresh("gitstub");
  const log = join(dir, "git.log");
  // Records each call, then answers ls-remote with an error: nothing is pushed anywhere.
  writeFileSync(join(dir, "git"), `#!/bin/sh\nprintf 'args:%s\\n' "$*" >> "${log}"\nprintf 'env:%s\\n' "$GIT_CONFIG_VALUE_0" >> "${log}"\ncase "$*" in *ls-remote*) exit 128 ;; esac\nexit 0\n`);
  chmodSync(join(dir, "git"), 0o755);
  const r = spawnSync(join(here, "pointer.sh"), ["30"], { encoding: "utf8", env: { ...process.env, PATH: `${dir}:${process.env["PATH"] ?? ""}`, GH_REPO: REPO, GH_TOKEN: "ghs_TOKEN123" } });
  assert.equal(r.status, 1, "the stub's ls-remote fails");
  const calls = readFileSync(log, "utf8").split("\n");
  const basic = Buffer.from("x-access-token:ghs_TOKEN123").toString("base64");
  assert.ok(calls.filter((l) => l.startsWith("args:")).every((l) => !l.includes("ghs_TOKEN123") && !l.includes(basic)), "not on any command line");
  assert.ok(calls.some((l) => l === `env:AUTHORIZATION: basic ${basic}`), "in GIT_CONFIG_VALUE_0");
});

// ── prune.sh ─────────────────────────────────────────────────────────────────────────────────

test("prune.sh: old releases and stray drafts go, only after a verified previous list", () => {
  const world = () => github({ setting: true, releases: [{ tag: "tools-5", immutable: true }, { tag: "tools-10", immutable: true }, { tag: "tools-20" }, { tag: "tools-30" }, { tag: "tools-25", draft: true }, { tag: "tools-30", draft: true }, { tag: "v0.1.0", prerelease: false }], tags: ["tools-5", "tools-10", "tools-20", "tools-30", "tools-15", "v0.1.0"] });
  const env = { KEEP: "tools-10 tools-20 tools-30", DELETE: "tools-5 tools-15 tools-20" };
  let gh = world();
  let r = run("prune.sh", [], { GH_STUB: gh.dir, PREVIOUS: "unverified", ...env });
  assert.match(r.stdout, /nothing is deleted/);
  assert.equal(gh.state().releases.length, 7);
  gh = world();
  r = run("prune.sh", [], { GH_STUB: gh.dir, PREVIOUS: "verified", ...env });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const left = gh.state().releases.map((x) => `${x.tag_name}${x.draft ? " (draft)" : ""}`).toSorted();
  assert.deepEqual(left, ["tools-10", "tools-20", "tools-30", "tools-30 (draft)", "v0.1.0"].toSorted(), "tools-5 and the draft tools-25 deleted; a kept tag listed in DELETE stays");
  assert.deepEqual([...gh.state().tags].toSorted(), ["tools-10", "tools-20", "tools-30", "v0.1.0"].toSorted(), "tags too, also one without a release");
  r = run("prune.sh", [], { GH_STUB: gh.dir, PREVIOUS: "verified", ...env });
  assert.equal(r.status, 0, `a re-run: ${r.stdout}${r.stderr}`);
  r = run("prune.sh", [], { GH_STUB: world().dir, PREVIOUS: "verified", KEEP: "tools-30", DELETE: "v0.1.0" });
  assert.equal(r.status, 1, "only tools releases");
});
// ── The smoke results, read on the runner ────────────────────────────────────────────────────

const row = (key: string, group: string, outcome: string) => ({ check: { key, group, name: key, outcome, detail: "d" }, baseline: "pass: d" });
const results = (rows: readonly unknown[]) => JSON.stringify({ rows });
const text = (t: string): Read => ({ ok: true, text: t });

test("the smoke results are parsed strictly; anything else is broken", () => {
  const good = [row("fast:a", "fast", "pass"), row("default:a", "default", "pass"), row("streamlink:c", "streamlink", "pass")];
  assert.equal(decide(text(results(good))).result, "pass");
  assert.equal(decide(text(results([...good, row("fast:b", "fast", "inconclusive")]))).result, "pass");
  assert.equal(decide(text(results(good.slice(1)))).result, "inconclusive");
  for (const [name, given] of [
    ["no file", { ok: false, problem: "the container wrote no results" }],
    ["not JSON", text("{")],
    ["no rows", text(results([]))],
    ["another outcome", text(results([row("fast:a", "fast", "great")]))],
    ["another group", text(results([row("x:a", "x", "pass")]))],
    ["an extra field", text(JSON.stringify({ rows: good, result: "pass" }))],
    ["an extra field in a check", text(results([{ ...good[0], check: { ...good[0]?.check, verdict: "pass" } }]))],
    ["a key twice", text(results([...good, row("fast:a", "fast", "pass")]))],
    ["a field too long", text(results([{ ...good[0], baseline: "x".repeat(3000) }]))],
    ["a number for a string", text(results([{ ...good[0], baseline: 1 }]))],
  ] as const) {
    const decided = decide(given);
    assert.equal(decided.result, "broken", name);
    assert.ok(decided.problem !== null, name);
  }
  assert.equal(parseResults(results(good)).ok, true);
});

/** What smoke-result.ts did: its exit status, everything it printed or put in the summary, and
 * its step outputs. */
interface ResultRun {
  readonly status: number | null;
  readonly printed: string;
  readonly output: string;
}

function readResults(path: string, extra: readonly string[] = []): ResultRun {
  const summary = join(scratch, `summary-${counter++}.md`);
  const output = join(scratch, `output-${counter++}`);
  writeFileSync(summary, "");
  const r = spawnSync(process.execPath, [join(here, "smoke-result.ts"), "--results", path, ...extra], { encoding: "utf8", timeout: 20_000, env: { ...process.env, GITHUB_STEP_SUMMARY: summary, GITHUB_OUTPUT: output } });
  return { status: r.status, printed: r.stdout + r.stderr + readFileSync(summary, "utf8"), output: existsSync(output) ? readFileSync(output, "utf8") : "" };
}

test("the results file is read only if it is a regular file, and none of it is quoted", { skip: !has("mkfifo") }, () => {
  const dir = fresh("results");
  const secret = join(dir, "runner-secret");
  writeFileSync(secret, "ghs_SECRETtoken123 and more");
  const cases: Array<readonly [string, string, RegExp]> = [];
  const link = join(dir, "link.json");
  symlinkSync(secret, link);
  cases.push(["a link", link, /results file is a link/]);
  const fifo = join(dir, "fifo.json");
  assert.equal(spawnSync("mkfifo", [fifo]).status, 0);
  cases.push(["a FIFO", fifo, /isn't a regular file/]);
  const folder = join(dir, "folder.json");
  mkdirSync(folder);
  cases.push(["a folder", folder, /isn't a regular file/]);
  const big = join(dir, "big.json");
  writeFileSync(big, "x".repeat(MAX_RESULTS_BYTES + 1));
  cases.push(["too large", big, /too large/]);
  const malformed = join(dir, "malformed.json");
  writeFileSync(malformed, "ghs_SECRETtoken123 {not json");
  cases.push(["malformed", malformed, /not the results format/]);
  const unknownCheck = join(dir, "shape.json");
  writeFileSync(unknownCheck, JSON.stringify({ rows: [{ check: { key: "ghs_SECRETtoken123" } }] }));
  cases.push(["a wrong shape", unknownCheck, /not the results format/]);
  cases.push(["missing", join(dir, "none.json"), /wrote no results/]);
  for (const [why, path, problem] of cases) {
    const started = Date.now();
    const r = readResults(path);
    assert.ok(Date.now() - started < 15_000, `${why}: doesn't block`);
    assert.equal(r.status, 1, `${why}: broken`);
    assert.match(r.printed, problem, why);
    assert.ok(!r.printed.includes("ghs_SECRET"), `${why}: nothing of the file is printed`);
    assert.match(r.output, /result=broken/, why);
  }
});

test("an inconclusive run tells the owner once a listable release has waited too long", () => {
  assert.ok(stalled("inconclusive", true, 49, 48));
  assert.ok(!stalled("inconclusive", true, 47, 48));
  assert.ok(!stalled("inconclusive", false, 100, 48), "nothing new to publish this run");
  assert.ok(!stalled("pass", true, 100, 48), "a passing run publishes it");
  assert.ok(!stalled("broken", true, 100, 48), "a broken run fails anyway");
  const out = join(scratch, "smoke-out.json");
  writeFileSync(out, results([row("fast:a", "fast", "inconclusive")]));
  const cli = (publishing: string, changed = "true") => readResults(out, ["--changed", changed, "--pending-hours", "60", "--stall-hours", "48", "--publishing", publishing]);
  const publishing = cli("true");
  assert.equal(publishing.status, 1, "a publishing run fails");
  assert.match(publishing.printed, /::error::.*stalled/);
  assert.match(publishing.output, /result=inconclusive/);
  const dry = cli("false");
  assert.equal(dry.status, 0, "a dry run only warns");
  assert.match(dry.printed, /::warning::.*stalled/);
  assert.equal(cli("true", "false").status, 0, "nothing new: no stall");
});

test("table cells carry no control characters from the container", () => {
  assert.equal(cell("a\r\n::error::x\u001b[31m|y z\u0000"), "a  ::error::x [31m\\|y z ");
  assert.equal(cell("x".repeat(400)).length, 300);
  const hostile = { check: { key: "k", group: "fast", name: "n\r::warning::w", outcome: "pass", detail: "d\n::add-mask::m" }, baseline: "b\r\n" } as const;
  assert.ok(!/[\r\n]::/.test(table([hostile]).split("\n").slice(2).join("")), "no line of the table starts a workflow command");
});

test("a tool that ignores SIGTERM is still stopped at the timeout", () => {
  const dir = fresh("stubborn");
  const tool = join(dir, "stubborn");
  writeFileSync(tool, "#!/bin/sh\ntrap '' TERM\nsleep 30\n");
  chmodSync(tool, 0o755);
  const started = Date.now();
  const r = runTool(tool, [], 1);
  assert.ok(Date.now() - started < 10_000, "killed, not waited for");
  assert.equal(r.ok, false);
});
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { decide, parseResults, stalled } from "./smoke-result.ts";

const here = import.meta.dirname;
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-publish-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
const has = (tool: string) => spawnSync("sh", ["-c", `command -v ${tool}`]).status === 0;
const sha = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex");

// ── A stub `gh`: a release kept in a folder ──────────────────────────────────────────────────

const STUB = `#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path"), crypto = require("node:crypto");
const dir = process.env.GH_STUB, assets = path.join(dir, "assets");
const args = process.argv.slice(2);
fs.appendFileSync(path.join(dir, "calls.log"), args.join(" ") + "\\n");
const has = (f) => fs.existsSync(path.join(dir, f));
const read = (f) => fs.readFileSync(path.join(dir, f), "utf8").trim();
const flag = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
const die = (message) => { process.stderr.write(message + "\\n"); process.exit(1); };
fs.mkdirSync(assets, { recursive: true });
if (args[0] === "api") {
  if (has("api-error")) die(read("api-error"));
  if (!has("release")) die("gh: Not Found (HTTP 404)");
  const list = fs.readdirSync(assets).map((name) => ({
    name,
    digest: has("digest-" + name) ? read("digest-" + name) : "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(path.join(assets, name))).digest("hex"),
    state: has("state-" + name) ? read("state-" + name) : "uploaded",
  }));
  process.stdout.write(JSON.stringify({ tag_name: "tools", assets: list }));
} else if (args[0] === "release" && args[1] === "create") {
  fs.writeFileSync(path.join(dir, "release"), "");
} else if (args[0] === "release" && args[1] === "download") {
  const out = flag("--dir");
  const patterns = args.flatMap((a, i) => (args[i - 1] === "--pattern" ? [a] : []));
  const found = patterns.filter((p) => fs.existsSync(path.join(assets, p)));
  if (found.length === 0) die("no assets match the file pattern");
  for (const p of found) fs.copyFileSync(path.join(assets, p), path.join(out, p));
} else if (args[0] === "release" && args[1] === "upload") {
  const file = args[3], name = path.basename(file);
  if (has("corrupt-upload")) fs.writeFileSync(path.join(assets, name), "not what was sent");
  else fs.copyFileSync(file, path.join(assets, name));
} else if (args[0] === "release" && args[1] === "delete-asset") {
  const name = args[3];
  for (const f of [path.join(assets, name), path.join(dir, "digest-" + name), path.join(dir, "state-" + name)]) fs.rmSync(f, { force: true });
} else {
  die("stub gh: unexpected " + args.join(" "));
}
`;

const bin = join(scratch, "bin");
mkdirSync(bin);
writeFileSync(join(bin, "gh"), STUB);
chmodSync(join(bin, "gh"), 0o755);

let counter = 0;
/** A fresh stub release; `release` false means the repository has no `tools` release. */
function stub(release: boolean): string {
  const dir = join(scratch, `gh-${counter++}`);
  mkdirSync(join(dir, "assets"), { recursive: true });
  if (release) writeFileSync(join(dir, "release"), "");
  return dir;
}

interface Ran {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

function run(script: string, args: readonly string[], env: Readonly<Record<string, string>>): Ran {
  const r = spawnSync(join(here, script), args, { encoding: "utf8", env: { ...process.env, PATH: `${bin}:${process.env["PATH"] ?? ""}`, GH_REPO: "owner/repo", ...env } });
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

// ── previous.sh ──────────────────────────────────────────────────────────────────────────────

/** A minisign key pair without a passphrase. */
interface Pair {
  /** The public key line. */
  readonly pub: string;
  /** The secret key file. */
  readonly key: string;
}

/** Ed25519, as the app reads: minisign 2 makes another kind unless asked (`-E`); 0.x has no `-E`. */
const ed25519 = spawnSync("minisign", ["-h"], { encoding: "utf8" }).stdout.includes("-E") ? ["-E"] : [];

function keypair(name: string): Pair {
  const pub = join(scratch, `${name}.pub`);
  const key = join(scratch, `${name}.key`);
  assert.equal(spawnSync("minisign", ["-G", ...ed25519, "-W", "-p", pub, "-s", key]).status, 0);
  return { pub: readFileSync(pub, "utf8").trim().split("\n").at(-1) ?? "", key };
}

function publishList(gh: string, key: string | null): void {
  const list = join(gh, "assets", "tools.json");
  writeFileSync(list, JSON.stringify({ schema: 1, app: "ghost-tv", kind: "tools", sequence: 1796472000, published: "x", tools: {} }));
  if (key !== null) assert.equal(spawnSync("minisign", ["-S", "-s", key, "-m", list]).status, 0);
}

const state = (dir: string) => readFileSync(join(dir, "state"), "utf8").trim();

test("previous.sh: what a published list is, and when a run stops", { skip: !has("minisign") }, () => {
  const tools = keypair("tools");
  const spare = keypair("tools-spare");
  const update = keypair("update");
  const keys = { PUBKEY: tools.pub, PUBKEY_SPARE: spare.pub };
  const out = () => join(scratch, `previous-${counter++}`);

  let dir = out();
  let r = run("previous.sh", [dir], { GH_STUB: stub(false), PUBLISHING: "true", ...keys });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(state(dir), "none", "GitHub's 404: no list yet");

  let gh = stub(true);
  writeFileSync(join(gh, "api-error"), "gh: Bad Gateway (HTTP 502)");
  r = run("previous.sh", [out()], { GH_STUB: gh, PUBLISHING: "false", ...keys });
  assert.equal(r.status, 1, "an outage isn't 'no list'");
  assert.match(r.stderr, /HTTP 502/);

  dir = out();
  r = run("previous.sh", [dir], { GH_STUB: stub(true), PUBLISHING: "true", ...keys });
  assert.equal(state(dir), "none", "a release without tools.json");

  gh = stub(true);
  publishList(gh, null);
  for (const publishing of ["true", "false"]) {
    r = run("previous.sh", [out()], { GH_STUB: gh, PUBLISHING: publishing, ...keys });
    assert.equal(r.status, 1, `a list without a signature stops any run (publishing ${publishing})`);
    assert.match(r.stderr, /no signature/);
  }

  gh = stub(true);
  publishList(gh, update.key);
  r = run("previous.sh", [out()], { GH_STUB: gh, PUBLISHING: "true", ...keys });
  assert.equal(r.status, 1, "signed with the update key: a publishing run stops");
  dir = out();
  r = run("previous.sh", [dir], { GH_STUB: gh, PUBLISHING: "false", ...keys });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(state(dir), "unverified", "a dry run warns and goes on as if there were none");
  assert.ok(!existsSync(join(dir, "tools.json")), "and doesn't keep it");
  assert.match(r.stdout, /::warning::/);

  gh = stub(true);
  publishList(gh, spare.key);
  dir = out();
  r = run("previous.sh", [dir], { GH_STUB: gh, PUBLISHING: "true", ...keys });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(state(dir), "verified", "signed with the spare tools key");

  gh = stub(true);
  publishList(gh, tools.key);
  dir = out();
  r = run("previous.sh", [dir], { GH_STUB: gh, PUBLISHING: "false", PUBKEY: "", PUBKEY_SPARE: "" });
  assert.equal(state(dir), "unverified", "no public key: a dry run can't trust it");
  r = run("previous.sh", [out()], { GH_STUB: gh, PUBLISHING: "true", PUBKEY: "", PUBKEY_SPARE: "" });
  assert.equal(r.status, 1, "nor can a publishing run");
});

// ── check-artifact.sh ────────────────────────────────────────────────────────────────────────

const ZIP = "streamlink-8.6.3-1-linux-x86_64-0a23f2d238da.zip";

/** An artifact as verify leaves it, and verify's outputs for it. */
interface Artifact {
  readonly dir: string;
  readonly env: Record<string, string>;
}

function artifact(): Artifact {
  const dir = join(scratch, `artifact-${counter++}`);
  mkdirSync(dir);
  writeFileSync(join(dir, ZIP), "repack");
  const zipSha = sha(join(dir, ZIP));
  const ytSha = "a".repeat(64);
  writeFileSync(
    join(dir, "tools.json"),
    JSON.stringify({ tools: { "yt-dlp": { targets: { "linux-x86_64": { url: "https://github.com/yt-dlp/yt-dlp/releases/download/x/y.zip", sha256: ytSha } } }, streamlink: { targets: { "linux-x86_64": { url: `https://github.com/quiet-ghost/ghost-tv/releases/download/tools/${ZIP}`, sha256: zipSha } } } } }),
  );
  return { dir, env: { LIST_SHA256: sha(join(dir, "tools.json")), TARGETS: [ytSha, zipSha].toSorted().join(" "), ASSETS: `${ZIP}=${zipSha}` } };
}

test("check-artifact.sh: every file is what verify made, and nothing else", () => {
  const ok = artifact();
  const r = run("check-artifact.sh", [ok.dir], ok.env);
  assert.equal(r.status, 0, r.stdout + r.stderr);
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
});

// ── publish.sh ───────────────────────────────────────────────────────────────────────────────

function signedArtifact(): string {
  const { dir } = artifact();
  writeFileSync(join(dir, "tools.json.minisig"), "signature");
  return dir;
}

const uploads = (gh: string) => readFileSync(join(gh, "calls.log"), "utf8").split("\n").filter((l) => l.startsWith("release upload"));

test("publish.sh: uploads checked by digest, never trusting a name", () => {
  // No release yet: created, everything uploaded.
  let gh = stub(false);
  let dir = signedArtifact();
  let r = run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "none", KEEP: "" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.ok(existsSync(join(gh, "release")));
  assert.deepEqual(readdirSync(join(gh, "assets")).toSorted(), [ZIP, "tools.json", "tools.json.minisig"]);

  // An asset of that name with another digest (or half uploaded) is replaced.
  gh = stub(true);
  dir = signedArtifact();
  writeFileSync(join(gh, "assets", ZIP), "a different file under the same name");
  r = run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "none", KEEP: "" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /replacing it/);
  assert.equal(sha(join(gh, "assets", ZIP)), sha(join(dir, ZIP)));
  gh = stub(true);
  copyFileSync(join(dir, ZIP), join(gh, "assets", ZIP));
  writeFileSync(join(gh, `state-${ZIP}`), "starter");
  assert.match(run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "none", KEEP: "" }).stdout, /\(starter\): replacing it/);

  // The same file already there: not uploaded again.
  gh = stub(true);
  copyFileSync(join(dir, ZIP), join(gh, "assets", ZIP));
  r = run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "none", KEEP: "" });
  assert.ok(!uploads(gh).some((l) => l.includes(ZIP)), "kept");

  // What GitHub holds after an upload is read back.
  gh = stub(true);
  writeFileSync(join(gh, "corrupt-upload"), "");
  r = run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "none", KEEP: "" });
  assert.equal(r.status, 1);
  assert.match(r.stdout, /was uploaded, but GitHub has/);
});

test("publish.sh: old repacks go only with a verified previous list", () => {
  const dir = signedArtifact();
  const old = ["streamlink-8.6.2-1-linux-x86_64-111111111111.zip", "streamlink-8.6.1-1-linux-x86_64-222222222222.zip"];
  const seeded = () => {
    const gh = stub(true);
    for (const name of old) writeFileSync(join(gh, "assets", name), name);
    return gh;
  };
  let gh = seeded();
  let r = run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "verified", KEEP: `${ZIP} ${old[0]}` });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.deepEqual(readdirSync(join(gh, "assets")).toSorted(), [old[0], ZIP, "tools.json", "tools.json.minisig"].toSorted(), "the previous list's repack stays");
  gh = seeded();
  r = run("publish.sh", [dir], { GH_STUB: gh, PREVIOUS: "unverified", KEEP: ZIP });
  assert.ok(old.every((name) => existsSync(join(gh, "assets", name))), "nothing deleted without a verified previous list");
});

// ── The smoke results, read on the runner ────────────────────────────────────────────────────

const row = (key: string, group: string, outcome: string) => ({ check: { key, group, name: key, outcome, detail: "d" }, baseline: "pass: d" });
const results = (rows: readonly unknown[]) => JSON.stringify({ rows });

test("the smoke results are parsed strictly; anything else is broken", () => {
  const good = [row("fast:a", "fast", "pass"), row("default:a", "default", "pass"), row("streamlink:c", "streamlink", "pass")];
  assert.equal(decide(results(good)).result, "pass");
  assert.equal(decide(results([...good, row("fast:b", "fast", "inconclusive")])).result, "pass");
  assert.equal(decide(results(good.slice(1))).result, "inconclusive");
  for (const [name, text] of [
    ["no file", null],
    ["not JSON", "{"],
    ["no rows", results([])],
    ["another outcome", results([row("fast:a", "fast", "great")])],
    ["another group", results([row("x:a", "x", "pass")])],
    ["an extra field", JSON.stringify({ rows: good, result: "pass" })],
    ["an extra field in a check", results([{ ...good[0], check: { ...good[0]?.check, verdict: "pass" } }])],
    ["a key twice", results([...good, row("fast:a", "fast", "pass")])],
    ["a field too long", results([{ ...good[0], baseline: "x".repeat(3000) }])],
    ["a number for a string", results([{ ...good[0], baseline: 1 }])],
  ] as const) {
    const decided = decide(text);
    assert.equal(decided.result, "broken", name);
    assert.ok(decided.problem !== null, name);
  }
  assert.equal(parseResults(results(good)).ok, true);
});

test("an inconclusive run tells the owner once a release has waited too long", () => {
  assert.ok(stalled("inconclusive", 49, 48));
  assert.ok(!stalled("inconclusive", 47, 48));
  assert.ok(!stalled("pass", 100, 48), "a passing run publishes it");
  assert.ok(!stalled("broken", 100, 48), "a broken run fails anyway");
  const out = join(scratch, "smoke-out.json");
  writeFileSync(out, results([row("fast:a", "fast", "inconclusive")]));
  const cli = spawnSync(process.execPath, [join(here, "smoke-result.ts"), "--results", out, "--pending-hours", "60", "--stall-hours", "48"], { encoding: "utf8", env: { ...process.env, GITHUB_STEP_SUMMARY: "", GITHUB_OUTPUT: join(scratch, "gh-out") } });
  assert.equal(cli.status, 1);
  assert.match(cli.stderr, /stalled/);
  assert.match(readFileSync(join(scratch, "gh-out"), "utf8"), /result=inconclusive/);
});
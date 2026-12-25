import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";

const script = join(import.meta.dirname, "runtime-reuse.ts");
const REPO = "quiet-ghost/ghost-tv";
const REPO_ID = "1234567";
const REPO_URL = `https://github.com/${REPO}`;
const SIGNER = `${REPO_URL}/.github/workflows/dev.yml@refs/heads/master`;
const PREDICATE = "https://slsa.dev/provenance/v1";
const INPUTS = [
  "scripts/runtime",
  "docs/runtime-builds.md",
  ".github/workflows/runtime.yml",
  ".github/workflows/dev.yml",
  ".github/workflows/dev-runtime.yml",
  "scripts/dev-channel/runtime-reuse.ts",
  "scripts/dev-channel/gh.ts",
  "scripts/release/sums.sh",
];
/** One file under each input, `scripts/runtime` being a folder. */
const FILES = INPUTS.map((path) => (path === "scripts/runtime" ? "scripts/runtime/patches/mpv/one.patch" : path));

// Spaces on purpose: every path the script is given or makes has them.
const scratch = mkdtempSync(join(tmpdir(), "ghost tv runtime reuse "));
after(() => rmSync(scratch, { recursive: true, force: true }));
let counter = 0;
const fresh = (name: string) => {
  const dir = join(scratch, `${name} ${counter++}`);
  mkdirSync(dir, { recursive: true });
  return dir;
};
const has = (tool: string) => spawnSync("sh", ["-c", `command -v ${tool}`]).status === 0;
const skip = { skip: !has("git") };
const sha = (content: string | Buffer) => createHash("sha256").update(content).digest("hex");

/**
 * A stand-in `gh`: the artifacts listing, `run download` and `attestation verify`, which like the
 * real one finds attestations by the file's digest and refuses what its flags rule out (unless
 * `ignoreFlags`, to show the script's own checks refuse).
 */
const STUB = String.raw`#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path"), crypto = require("node:crypto");
const dir = process.env.GH_STUB, args = process.argv.slice(2);
fs.appendFileSync(path.join(dir, "calls.log"), JSON.stringify(args) + "\n");
const s = JSON.parse(fs.readFileSync(path.join(dir, "state.json"), "utf8"));
const die = (message) => { process.stderr.write(message + "\n"); process.exit(1); };
const flag = (name) => args.includes(name) ? args[args.indexOf(name) + 1] : undefined;
const call = args[0] === "api" ? "api" : args[0] === "run" && args[1] === "download" ? "download" : args[0] === "attestation" && args[1] === "verify" ? "verify" : die("unknown command");
if (s.fail[call] !== undefined) die(s.fail[call]);
if (s.answers[call] !== undefined) { process.stdout.write(s.answers[call]); process.exit(0); }
if (call === "api") {
  const url = new URL("https://api.invalid/" + args[1]);
  if (url.pathname !== "/repos/" + process.env.GH_REPO + "/actions/artifacts") die("gh: Not Found (HTTP 404)");
  const found = s.artifacts.filter((a) => a.name === url.searchParams.get("name"));
  process.stdout.write(JSON.stringify({ total_count: found.length, artifacts: found.slice(0, Number(url.searchParams.get("per_page") ?? 30)) }));
} else if (call === "download") {
  const from = s.runs[args[2]] ?? die("no valid artifacts found to download");
  fs.cpSync(from, flag("--dir"), { recursive: true, verbatimSymlinks: true });
} else {
  const digest = crypto.createHash("sha256").update(fs.readFileSync(args[2])).digest("hex");
  let found = s.attestations.filter((a) => a.subject.some((x) => x.digest.sha256 === digest));
  if (found.length === 0) die("Error: HTTP 404: Not Found (no attestations for sha256:" + digest + ")");
  if (!s.ignoreFlags) {
    let why = "";
    found = found.filter((a) => {
      const c = a.certificate;
      const wrong = (name, want, got) => { if (want !== undefined && want !== got) why = "Error: expected " + name + " to be " + want + ", got " + got; return want !== undefined && want !== got; };
      return !(wrong("SAN", flag("--cert-identity"), c.subjectAlternativeName)
        || wrong("SourceRepositoryRef", flag("--source-ref"), c.sourceRepositoryRef)
        || wrong("SourceRepositoryURI", "https://github.com/" + flag("--repo"), c.sourceRepositoryURI)
        || wrong("Issuer", "https://token.actions.githubusercontent.com", c.issuer)
        || wrong("RunnerEnvironment", args.includes("--deny-self-hosted-runners") ? "github-hosted" : undefined, c.runnerEnvironment)
        || wrong("predicateType", flag("--predicate-type"), a.predicateType));
    });
    if (found.length === 0) die(why);
  }
  process.stdout.write(JSON.stringify(found.map((a) => ({
    attestation: { bundle: {} },
    verificationResult: {
      mediaType: "application/vnd.dev.sigstore.verificationresult+json;version=0.1",
      signature: { certificate: a.certificate },
      verifiedTimestamps: a.times.map((timestamp) => ({ type: "Tlog", uri: "https://rekor.sigstore.dev", timestamp })),
      statement: { _type: "https://in-toto.io/Statement/v1", subject: a.subject, predicateType: a.predicateType },
    },
  }))));
}
`;

const bin = fresh("bin");
writeFileSync(join(bin, "gh"), STUB);
chmodSync(join(bin, "gh"), 0o755);

const clean: NodeJS.ProcessEnv = { ...process.env, PATH: `${bin}:${process.env["PATH"] ?? ""}`, GH_REPO: REPO, GITHUB_REPOSITORY_ID: REPO_ID, GH_TOKEN: "", GITHUB_OUTPUT: "", GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };

// ── the repository ───────────────────────────────────────────────────────────────────────────

const repo = fresh("repo");
function git(...args: readonly string[]): string {
  const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { cwd: repo, encoding: "utf8", env: clean });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr}`);
  return r.stdout.trim();
}
function change(path: string, content: string): string {
  mkdirSync(dirname(join(repo, path)), { recursive: true });
  writeFileSync(join(repo, path), content);
  git("add", "--", path);
  git("commit", "-q", "-m", path);
  return git("rev-parse", "HEAD");
}
/** `built` made the runtime, `head` is built now, `side` isn't in head's history. */
const commits = { built: "", head: "", side: "" };
if (has("git")) {
  git("init", "-q", "-b", "master");
  for (const path of FILES) change(path, `${path}\n`);
  commits.built = git("rev-parse", "HEAD");
  commits.head = change("README.md", "one\n");
  git("checkout", "-q", "-b", "side", commits.built);
  commits.side = change("README.md", "side\n");
  git("checkout", "-q", "master");
}
/** A commit on top of head that changes one file. */
function changedOnHead(path: string, content: string): string {
  git("checkout", "-q", "--detach", commits.head);
  const made = change(path, content);
  git("checkout", "-q", "master");
  return made;
}

function artifactName(platform: string, at: string): string {
  const listed = INPUTS.map((path) => spawnSync("git", ["ls-tree", "-r", "-z", "--full-tree", at, "--", path], { cwd: repo, env: clean }).stdout);
  return `runtime-${platform}-x64-${sha(Buffer.concat(listed)).slice(0, 16)}`;
}

// ── what GitHub holds ────────────────────────────────────────────────────────────────────────

interface Listed {
  name: string;
  expired: boolean;
  size_in_bytes: number;
  created_at: string;
  workflow_run: { id: number; repository_id: number; head_repository_id: number; head_branch: string };
}

interface Attestation {
  certificate: { [field: string]: string | undefined };
  times: string[];
  subject: { name: string; digest: { sha256: string } }[];
  predicateType: string;
}

interface Scene {
  artifacts: Listed[];
  runs: { [id: string]: string };
  attestations: Attestation[];
  ignoreFlags: boolean;
  fail: { api?: string; download?: string; verify?: string };
  answers: { api?: string; verify?: string };
}

const scene = (): Scene => ({ artifacts: [], runs: {}, attestations: [], ignoreFlags: false, fail: {}, answers: {} });

const STEM = (platform: string, version = "0.42.0") => `libmpv-${version}-ffmpeg-9.0.3-lgpl-${platform}-x64`;
const ARCHIVE = (platform: string) => `${STEM(platform)}.${platform === "linux" ? "tar.xz" : "zip"}`;

const sums = (files: ReadonlyMap<string, string>) => [...files].filter(([name]) => name !== "SHA256SUMS").map(([name, content]) => `${sha(content)}  ${name}\n`).join("");

/** The four files a build job uploads. */
function runtime(platform: string, made: string, salt = ""): Map<string, string> {
  const files = new Map([
    [ARCHIVE(platform), `package ${platform} ${salt}`],
    [`${STEM(platform)}.manifest.json`, JSON.stringify({ platform: `${platform}-x64`, build: { commit: made }, salt })],
    [`${STEM(platform)}-sources.tar`, `sources ${platform} ${salt}`],
  ]);
  files.set("SHA256SUMS", sums(files));
  return files;
}

/** The time `ms` ago, written with an offset as `gh` writes it. */
function ago(ms: number, offset = -5): string {
  const local = new Date(Date.now() - ms + offset * 3_600_000).toISOString().slice(0, 19);
  return `${local}${offset < 0 ? "-" : "+"}${String(Math.abs(offset)).padStart(2, "0")}:00`;
}
const HOUR = 3_600_000;
const DAY = 24 * HOUR;

function attestation(files: ReadonlyMap<string, string>, made: string, runId: number): Attestation {
  return {
    certificate: {
      subjectAlternativeName: SIGNER,
      issuer: "https://token.actions.githubusercontent.com",
      buildSignerURI: SIGNER,
      buildSignerDigest: made,
      buildConfigURI: SIGNER,
      buildConfigDigest: made,
      buildTrigger: "push",
      runnerEnvironment: "github-hosted",
      sourceRepositoryURI: REPO_URL,
      sourceRepositoryDigest: made,
      sourceRepositoryRef: "refs/heads/master",
      sourceRepositoryIdentifier: REPO_ID,
      runInvocationURI: `${REPO_URL}/actions/runs/${runId}/attempts/1`,
    },
    times: [ago(2 * DAY)],
    subject: [...files].map(([name, content]) => ({ name, digest: { sha256: sha(content) } })),
    predicateType: PREDICATE,
  };
}

interface Offer {
  readonly platform?: string;
  readonly runId?: number;
  readonly made?: string;
  readonly at?: string;
  readonly files?: Map<string, string>;
}

/** A run's artifact with its attestation: what an earlier dev build leaves behind. */
function offer(world: Scene, options: Offer = {}) {
  const { platform = "linux", runId = 100, made = commits.built, at = commits.head } = options;
  const files = options.files ?? runtime(platform, made);
  const dir = fresh(`run ${runId}`);
  for (const [name, content] of files) writeFileSync(join(dir, name), content);
  const listed: Listed = {
    name: artifactName(platform, at),
    expired: false,
    size_in_bytes: 90_000_000,
    created_at: new Date(1_700_000_000_000 + runId * 1000).toISOString(),
    workflow_run: { id: runId, repository_id: Number(REPO_ID), head_repository_id: Number(REPO_ID), head_branch: "master" },
  };
  world.artifacts.push(listed);
  world.runs[runId] = dir;
  const signed = attestation(files, made, runId);
  world.attestations.push(signed);
  return { files, dir, listed, signed };
}

// ── running it ───────────────────────────────────────────────────────────────────────────────

interface Options {
  readonly platform?: string;
  readonly at?: string;
  readonly out?: (parent: string) => string;
  readonly env?: NodeJS.ProcessEnv;
  readonly args?: readonly string[];
}

function reuse(world: Scene, options: Options = {}) {
  const stub = fresh("gh");
  writeFileSync(join(stub, "state.json"), JSON.stringify(world));
  writeFileSync(join(stub, "calls.log"), "");
  const output = join(stub, "output");
  appendFileSync(output, "");
  const parent = fresh("case");
  const out = options.out?.(parent) ?? join(parent, "the out");
  const args = options.args ?? ["--platform", options.platform ?? "linux", "--commit", options.at ?? commits.head, "--out", out];
  const r = spawnSync(process.execPath, [script, ...args], { cwd: repo, encoding: "utf8", env: { ...clean, GH_STUB: stub, GITHUB_OUTPUT: output, ...options.env } });
  const lines = readFileSync(output, "utf8").split("\n").filter((l) => l !== "");
  const values = new Map(lines.map((l) => [l.slice(0, l.indexOf("=")), l.slice(l.indexOf("=") + 1)] as const));
  const calls: string[][] = readFileSync(join(stub, "calls.log"), "utf8").split("\n").filter((l) => l !== "").map((l) => JSON.parse(l));
  const warnings = r.stdout.split("\n").filter((l) => l.startsWith("::warning::"));
  return { status: r.status, stdout: r.stdout, stderr: r.stderr, out, parent, lines, values, calls, warnings };
}

type Ran = ReturnType<typeof reuse>;
const downloads = (r: Ran) => r.calls.filter((c) => c[0] === "run").map((c) => Number(c[2]));

/** Decided to build from source, and left nothing behind. */
function refused(r: Ran, why: RegExp, label = "") {
  assert.equal(r.status, 0, `${label} ${r.stderr}`);
  assert.equal(r.values.get("reused"), "false", `${label} ${r.stdout}`);
  assert.match(r.values.get("why") ?? "", why, label);
  assert.ok(!existsSync(r.out), `${label}: --out was made`);
  assert.deepEqual(readdirSync(r.parent), [], `${label}: something was left beside --out`);
  assert.deepEqual(r.lines.map((l) => l.split("=")[0]), ["artifact", "why", "reused"], label);
}

/** As `refused`, for something found and turned down: it's said in a warning. */
function rejected(r: Ran, why: RegExp, label = "") {
  refused(r, why, label);
  assert.equal(r.warnings.length, 1, `${label} ${r.stdout}`);
  assert.match(r.warnings[0] ?? "", /built from source instead/, label);
}

function reused(r: Ran, files: ReadonlyMap<string, string>, label = "") {
  assert.equal(r.status, 0, `${label} ${r.stderr}`);
  assert.equal(r.values.get("reused"), "true", `${label} ${r.stdout}`);
  assert.deepEqual(readdirSync(r.out).toSorted(), [...files.keys()].toSorted(), label);
  for (const [name, content] of files) assert.equal(readFileSync(join(r.out, name), "utf8"), content, `${label} ${name}`);
  assert.deepEqual(readdirSync(r.parent), ["the out"], `${label}: a download was left beside --out`);
  assert.equal(r.lines.at(-1), "reused=true", label);
}

// ── tests ────────────────────────────────────────────────────────────────────────────────────

for (const platform of ["linux", "windows"]) {
  test(`${platform}: an earlier master runtime with its provenance is reused`, skip, () => {
    const world = scene();
    const { files } = offer(world, { platform });
    const r = reuse(world, { platform });
    reused(r, files);
    assert.deepEqual(r.lines, [`artifact=${artifactName(platform, commits.head)}`, `why=built from source by ${REPO_URL}/actions/runs/100 at ${commits.built.slice(0, 7)}, provenance verified`, "reused=true"]);
    assert.equal(r.stdout, `${r.lines.join("\n")}\n`);
    assert.deepEqual(r.calls[0], ["api", `repos/${REPO}/actions/artifacts?name=${artifactName(platform, commits.head)}&per_page=100`]);
    assert.deepEqual(r.calls[1]?.slice(0, 7), ["run", "download", "100", "--repo", REPO, "--name", artifactName(platform, commits.head)]);
    const verified = r.calls.slice(2);
    assert.deepEqual(verified.map((c) => c[2]?.split("/").at(-1)).toSorted(), [...files.keys()].toSorted(), "each of the four is verified");
    for (const c of verified) {
      assert.deepEqual(c.slice(3), ["--repo", REPO, "--cert-identity", SIGNER, "--source-ref", "refs/heads/master", "--deny-self-hosted-runners", "--predicate-type", PREDICATE, "--format", "json"]);
    }
  });
}

test("--out may be an empty folder; anything else there stops it, untouched", skip, () => {
  const world = scene();
  const { files } = offer(world);
  const empty = reuse(world, { out: (parent) => (mkdirSync(join(parent, "the out")), join(parent, "the out")) });
  reused(empty, files);
  const full = reuse(world, { out: (parent) => (mkdirSync(join(parent, "o")), writeFileSync(join(parent, "o", "kept"), "k"), join(parent, "o")) });
  assert.equal(full.status, 1);
  assert.deepEqual(readdirSync(full.out), ["kept"]);
  const file = reuse(world, { out: (parent) => (writeFileSync(join(parent, "o"), "k"), join(parent, "o")) });
  assert.equal(file.status, 1);
  assert.equal(readFileSync(file.out, "utf8"), "k");
  const link = reuse(world, { out: (parent) => (mkdirSync(join(parent, "to")), symlinkSync("to", join(parent, "o")), join(parent, "o")) });
  assert.equal(link.status, 1);
  assert.deepEqual(readdirSync(join(link.parent, "to")), []);
  for (const r of [full, file, link]) assert.deepEqual([r.lines, r.calls], [[], []]);
});

test("no artifact of that name: built from source, with no warning", skip, () => {
  const world = scene();
  offer(world, { platform: "windows" });
  const r = reuse(world);
  refused(r, /no earlier master runtime is named runtime-linux-x64-[0-9a-f]{16}$/);
  assert.equal(r.warnings.length, 0);
});

test("an expired, other branch's, fork's or oversized artifact is never downloaded", skip, () => {
  const changes: readonly [string, (a: Listed) => void][] = [
    ["expired", (a) => (a.expired = true)],
    ["branch", (a) => (a.workflow_run.head_branch = "feature")],
    ["another repository's run", (a) => (a.workflow_run.repository_id = 1)],
    ["fork", (a) => (a.workflow_run.head_repository_id = 1)],
    ["size", (a) => (a.size_in_bytes = 300 * 1024 * 1024 + 1)],
  ];
  for (const [label, alter] of changes) {
    const world = scene();
    alter(offer(world).listed);
    const r = reuse(world);
    refused(r, /no earlier master runtime/, label);
    assert.deepEqual(downloads(r), [], label);
  }
});

test("a package changed after it was attested is refused, though SHA256SUMS agrees with it", skip, () => {
  const world = scene();
  const { files, dir } = offer(world);
  files.set(ARCHIVE("linux"), "another package");
  for (const [name, content] of [[ARCHIVE("linux"), "another package"], ["SHA256SUMS", sums(files)]] as const) writeFileSync(join(dir, name), content);
  rejected(reuse(world), /provenance of .* isn't verified: .*no attestations/);
});

test("SHA256SUMS must list exactly the other three with their digests", skip, () => {
  const changes: readonly [string, (text: string) => string][] = [
    ["a wrong digest", (t) => t.replace(/^./, (c) => (c === "0" ? "1" : "0"))],
    ["a line short", (t) => t.split("\n").slice(1).join("\n")],
    ["a line twice", (t) => `${t}${t.split("\n")[0]}\n`],
    ["one listed twice for another", (t) => `${t.split("\n")[0]}\n${t.split("\n")[0]}\n${t.split("\n")[2]}\n`],
    ["a file that isn't there", (t) => `${t}${sha("x")}  other\n`],
    ["itself", (t) => `${t}${sha(t)}  SHA256SUMS\n`],
    ["nothing", () => ""],
  ];
  for (const [label, alter] of changes) {
    const world = scene();
    const files = runtime("linux", commits.built);
    files.set("SHA256SUMS", alter(files.get("SHA256SUMS") ?? ""));
    offer(world, { files });
    rejected(reuse(world), /SHA256SUMS doesn't list exactly/, label);
  }
});

test("the download must be the four files of one package and nothing else", skip, () => {
  const changes: readonly [string, (dir: string) => void, RegExp][] = [
    ["an extra file", (d) => writeFileSync(join(d, "extra"), "x"), /aren't exactly/],
    ["a hidden file", (d) => writeFileSync(join(d, ".hidden"), "x"), /aren't exactly/],
    ["a folder", (d) => mkdirSync(join(d, "test")), /isn't a plain file/],
    ["a link", (d) => (rmSync(join(d, ARCHIVE("linux"))), symlinkSync("/etc/hostname", join(d, ARCHIVE("linux")))), /isn't a plain file/],
    ["no sources", (d) => rmSync(join(d, `${STEM("linux")}-sources.tar`)), /aren't exactly/],
    ["sources of another version", (d) => (rmSync(join(d, `${STEM("linux")}-sources.tar`)), writeFileSync(join(d, `${STEM("linux", "0.41.0")}-sources.tar`), "s")), /aren't exactly/],
    ["two packages", (d) => writeFileSync(join(d, `${STEM("linux", "0.41.0")}.tar.xz`), "p"), /exactly one linux package/],
    ["no package", (d) => rmSync(join(d, ARCHIVE("linux"))), /exactly one linux package/],
  ];
  for (const [label, alter, why] of changes) {
    const world = scene();
    alter(offer(world).dir);
    rejected(reuse(world), why, label);
  }
  const other = scene();
  offer(other, { files: runtime("windows", commits.built) });
  rejected(reuse(other), /exactly one linux package/, "the other platform's files");
});

test("a runtime nobody attested is refused", skip, () => {
  const world = scene();
  offer(world);
  world.attestations = [];
  rejected(reuse(world), /isn't verified: Error: HTTP 404/);
});

const elsewhere: readonly [string, { [field: string]: string }, RegExp][] = [
  ["a branch", { subjectAlternativeName: SIGNER.replace("master", "feature"), buildSignerURI: SIGNER.replace("master", "feature"), sourceRepositoryRef: "refs/heads/feature" }, /expected SAN|its subjectAlternativeName is .*feature/],
  ["a pull request", { subjectAlternativeName: SIGNER.replace("refs/heads/master", "refs/pull/7/merge"), sourceRepositoryRef: "refs/pull/7/merge", buildTrigger: "pull_request" }, /expected SAN|its subjectAlternativeName is .*pull/],
  ["another workflow file", { subjectAlternativeName: SIGNER.replace("dev.yml", "runtime.yml"), buildSignerURI: SIGNER.replace("dev.yml", "runtime.yml") }, /expected SAN|its subjectAlternativeName is .*\/runtime\.yml/],
  ["the workflow that only builds", { subjectAlternativeName: SIGNER.replace("dev.yml", "dev-runtime.yml"), buildSignerURI: SIGNER.replace("dev.yml", "dev-runtime.yml") }, /expected SAN|its subjectAlternativeName is .*\/dev-runtime\.yml/],
];
for (const [who, fields, why] of elsewhere) {
  for (const ignoreFlags of [false, true]) {
    test(`made by ${who}: refused ${ignoreFlags ? "even if gh let it through" : "by gh"}`, skip, () => {
      const world = scene();
      world.ignoreFlags = ignoreFlags;
      Object.assign(offer(world).signed.certificate, fields);
      rejected(reuse(world), why);
    });
  }
}

test("every certificate field is checked here too, whatever gh lets through", skip, () => {
  const other = "a".repeat(40);
  const wrong: readonly [string, string | undefined][] = [
    ["subjectAlternativeName", `${SIGNER}x`],
    ["buildSignerURI", SIGNER.replace("master", "feature")],
    ["buildSignerURI", SIGNER.replace("dev.yml", "dev-runtime.yml")],
    ["buildConfigURI", `${REPO_URL}/.github/workflows/release.yml@refs/heads/master`],
    ["issuer", "https://token.actions.githubusercontent.com/enterprise"],
    ["sourceRepositoryURI", "https://github.com/someone/ghost-tv"],
    ["sourceRepositoryIdentifier", "7654321"],
    ["sourceRepositoryRef", "refs/tags/master"],
    ["runnerEnvironment", "self-hosted"],
    ["buildTrigger", "pull_request_target"],
    ["buildTrigger", "schedule"],
    ["sourceRepositoryDigest", other],
    ["buildSignerDigest", other],
    ["buildConfigDigest", other],
    ["runInvocationURI", "https://github.com/someone/ghost-tv/actions/runs/1/attempts/1"],
    ["runInvocationURI", `${REPO_URL}/actions/runs/1`],
  ];
  const fields = Object.keys(attestation(new Map(), commits.built, 1).certificate);
  for (const [field, value] of [...wrong, ...fields.map((name) => [name, undefined] as const)]) {
    const world = scene();
    world.ignoreFlags = true;
    offer(world).signed.certificate[field] = value;
    rejected(reuse(world), /no attestation of .* counts/, `${field}=${value}`);
  }
  const short = scene();
  offer(short, { made: commits.built.slice(0, 12) });
  rejected(reuse(short), /digests aren't one commit/, "a short commit");
});

test("the subjects must have this file's name with its digest, and the statement must be provenance", skip, () => {
  const renamed = scene();
  const { signed } = offer(renamed);
  for (const subject of signed.subject) subject.name = `other-${subject.name}`;
  rejected(reuse(renamed), /subjects don't have this file's name/);
  const other = scene();
  other.ignoreFlags = true;
  offer(other).signed.predicateType = "https://spdx.dev/Document";
  rejected(reuse(other), /isn't a provenance statement/);
});

test("files of two runs mixed are refused, though each is attested", skip, () => {
  const world = scene();
  const first = offer(world, { runId: 100 });
  const second = offer(world, { runId: 101, files: runtime("linux", commits.built, "second") });
  world.artifacts = world.artifacts.filter((a) => a.workflow_run.id === 101);
  for (const name of [ARCHIVE("linux"), `${STEM("linux")}-sources.tar`]) writeFileSync(join(second.dir, name), first.files.get(name) ?? "");
  const mixed = new Map(second.files).set(ARCHIVE("linux"), first.files.get(ARCHIVE("linux")) ?? "").set(`${STEM("linux")}-sources.tar`, first.files.get(`${STEM("linux")}-sources.tar`) ?? "");
  writeFileSync(join(second.dir, "SHA256SUMS"), sums(mixed));
  world.attestations.push(attestation(new Map([["SHA256SUMS", sums(mixed)]]), commits.built, 101));
  rejected(reuse(world), /no one commit and run made all four files/);
});

test("several attestations of a file: one that counts is enough", skip, () => {
  const world = scene();
  world.ignoreFlags = true;
  const { files, signed } = offer(world);
  const bad = attestation(files, commits.built, 90);
  bad.certificate["sourceRepositoryRef"] = "refs/heads/feature";
  const side = attestation(files, commits.side, 91);
  const old = attestation(files, commits.built, 92);
  old.times = [ago(30 * DAY)];
  // The ones that don't count come first; `side` counts per file and falls at the history check.
  world.attestations = [bad, old, side, signed];
  const r = reuse(world);
  reused(r, files);
  assert.match(r.values.get("why") ?? "", /actions\/runs\/100 at /);
});

test("the runtime's commit must be in the history of the one being built", skip, () => {
  const world = scene();
  offer(world, { made: commits.side });
  rejected(reuse(world), /isn't an ancestor of/);
  const unknown = scene();
  offer(unknown, { made: "b".repeat(40) });
  rejected(reuse(unknown), /isn't an ancestor of/);
});

for (const path of FILES) {
  test(`a change to ${path} since the runtime was made refuses it, whatever its artifact is called`, skip, () => {
    const at = changedOnHead(path, "changed\n");
    assert.notEqual(artifactName("linux", at), artifactName("linux", commits.head), "the name follows the inputs");
    const world = scene();
    offer(world, { at });
    rejected(reuse(world, { at }), /what decides the runtime changed since its commit/);
  });
}

test("the manifest must be of this platform's build of that commit", skip, () => {
  for (const manifest of [{ platform: "linux-x64", build: { commit: commits.head } }, { platform: "windows-x64", build: { commit: commits.built } }, {}, null]) {
    const world = scene();
    const files = runtime("linux", commits.built);
    files.set(`${STEM("linux")}.manifest.json`, JSON.stringify(manifest));
    files.set("SHA256SUMS", sums(files));
    offer(world, { files });
    rejected(reuse(world), /manifest isn't of a linux-x64 build/, JSON.stringify(manifest));
  }
  const world = scene();
  const files = runtime("linux", commits.built);
  files.set(`${STEM("linux")}.manifest.json`, "not JSON");
  files.set("SHA256SUMS", sums(files));
  offer(world, { files });
  rejected(reuse(world), /couldn't be checked/);
});

test("the signed time must be within 14 days, whatever the offset it's written with", skip, () => {
  for (const [label, times] of [["13 days", [ago(13 * DAY, 9)]], ["a little ahead", [ago(-HOUR / 2)]]] as const) {
    const world = scene();
    const { files, signed } = offer(world);
    signed.times = [...times];
    reused(reuse(world), files, label);
  }
  const stale: readonly [string, string[]][] = [
    ["15 days", [ago(15 * DAY, 9)]],
    ["just over", [ago(14 * DAY + HOUR)]],
    ["ahead", [ago(-2 * HOUR)]],
    ["none", []],
    ["no offset", [ago(DAY).slice(0, 19)]],
    ["not a time", ["yesterday"]],
    ["one of two too old", [ago(DAY), ago(20 * DAY)]],
  ];
  for (const [label, times] of stale) {
    const world = scene();
    offer(world).signed.times = times;
    rejected(reuse(world), /signed time .* isn't within the last 14 days/, label);
  }
});

test("gh failing at any call is a build from source, on one line", skip, () => {
  for (const call of ["api", "download", "verify"] as const) {
    const world = scene();
    offer(world);
    world.fail[call] = "gh: HTTP 502: Bad Gateway\nreused=true\n::error::not ours";
    const r = reuse(world);
    refused(r, /HTTP 502: Bad Gateway reused=true ::error::not ours/, call);
    assert.equal(r.warnings.length, 1, call);
    assert.equal(r.stdout.split("\n").filter((l) => l.startsWith("::error") || l === "reused=true").length, 0, call);
  }
});

test("an answer that isn't what gh gives is a build from source", skip, () => {
  const answers: readonly ["api" | "verify", string][] = [["api", "<html>"], ["api", "null"], ["api", "{}"], ["api", '{"artifacts":[null]}'], ["verify", ""], ["verify", "{}"], ["verify", "[]"], ["verify", "[null]"]];
  for (const [call, answer] of answers) {
    const world = scene();
    offer(world);
    world.answers[call] = answer;
    refused(reuse(world), /built from source/, `${call} ${answer}`);
  }
});

test("no gh at all is a build from source", skip, () => {
  const only = fresh("only git");
  symlinkSync(spawnSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).stdout.trim(), join(only, "git"));
  refused(reuse(scene(), { env: { PATH: only } }), /earlier runtimes can't be listed: .*ENOENT/);
});

test("a refused newest runtime doesn't hide a good older one; at most three are tried", skip, () => {
  const world = scene();
  const older = offer(world, { runId: 100 });
  offer(world, { runId: 101, files: runtime("linux", commits.built, "forged") });
  world.attestations.pop();
  const r = reuse(world);
  reused(r, older.files);
  assert.deepEqual(downloads(r), [101, 100]);
  assert.equal(r.warnings.length, 1);
  assert.match(r.warnings[0] ?? "", /run 101 is refused.*An older one is tried\./);

  for (const runId of [102, 103]) {
    offer(world, { runId, files: runtime("linux", commits.built, `forged ${runId}`) });
    world.attestations.pop();
  }
  const limited = reuse(world);
  refused(limited, /the earlier runtime was refused \(run 103:/);
  assert.deepEqual(downloads(limited), [103, 102, 101]);
  assert.equal(limited.warnings.length, 3);
  assert.match(limited.warnings[2] ?? "", /built from source instead/);
});

test("wrong arguments and inputs git can't read stop it, naming no artifact", skip, () => {
  const good = ["--platform", "linux", "--commit", commits.head, "--out", join(scratch, "never")];
  const cases: readonly [string, Options][] = [
    ["platform", { args: good.with(1, "macos") }],
    ["short commit", { args: good.with(3, "abc") }],
    ["no out", { args: good.slice(0, 4) }],
    ["unknown option", { args: [...good, "--force"] }],
    ["no repository", { env: { GH_REPO: "" } }],
    ["no repository id", { env: { GITHUB_REPOSITORY_ID: "" } }],
    ["unknown commit", { at: "c".repeat(40) }],
  ];
  for (const [label, options] of cases) {
    const r = reuse(scene(), options);
    assert.equal(r.status, 1, label);
    assert.deepEqual([r.stdout, r.lines, r.calls], ["", [], []], label);
  }
  git("checkout", "-q", "--detach", commits.head);
  git("rm", "-q", "scripts/release/sums.sh");
  git("commit", "-q", "-m", "gone");
  const gone = git("rev-parse", "HEAD");
  git("checkout", "-q", "master");
  const r = reuse(scene(), { at: gone });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /scripts\/release\/sums\.sh isn't there/);
  assert.deepEqual(r.lines, []);
});
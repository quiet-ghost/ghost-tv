import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { type Options, REPO, type Release, type WorkflowRun, type World, assetPath, github as stubGithub, patch, stubBin } from "../release/stub-github.ts";
import { DEV_NUMBER_MAX, cleanChange, devTag, devVersion, parseDevVersion } from "./version.ts";

const here = import.meta.dirname;
const root = join(here, "..", "..");
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-dev-channel-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
let counter = 0;
const fresh = (name: string) => {
  const dir = join(scratch, `${name}-${counter++}`);
  mkdirSync(dir, { recursive: true });
  return dir;
};
const has = (tool: string) => spawnSync("sh", ["-c", `command -v ${tool}`]).status === 0;
const publishing = has("git") && has("jq") && has("minisign");
const sha = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex");

const bin = stubBin(join(scratch, "bin"));
const github = (options: Options = {}): World => stubGithub(join(scratch, `gh-${counter++}`), options);
/** Nothing of the machine's git settings or token, and not the CI step's output files. */
const clean: NodeJS.ProcessEnv = { ...process.env, PATH: `${bin}:${process.env["PATH"] ?? ""}`, GH_REPO: REPO, GH_TOKEN: "", GITHUB_OUTPUT: "", GITHUB_STEP_SUMMARY: "", GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1", CHANGE: "", SIGNING_PASSWORD: "", GITHUB_LAG_WAITS: "0 0 0 0 0" };

interface Ran {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

function run(command: string, args: readonly string[], env: Readonly<Record<string, string>> = {}, cwd = scratch): Ran {
  const r = spawnSync(command, args, { cwd, encoding: "utf8", env: { ...clean, ...env } });
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}
const node = (script: string, args: readonly string[], env: Readonly<Record<string, string>> = {}, cwd = scratch) => run(process.execPath, [join(here, script), ...args], env, cwd);

function git(cwd: string, ...args: readonly string[]): string {
  const r = run("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], {}, cwd);
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr}`);
  return r.stdout.trim();
}

// ── version.ts ───────────────────────────────────────────────────────────────────────────────

test("versions: exactly one shape, within the pointer's bound", () => {
  assert.deepEqual(parseDevVersion("0.0.0-dev-34"), { number: 34, test: false });
  assert.deepEqual(parseDevVersion("0.0.0-dev-35-test"), { number: 35, test: true });
  assert.deepEqual(parseDevVersion(devVersion(DEV_NUMBER_MAX, false)), { number: DEV_NUMBER_MAX, test: false });
  for (const bad of ["0.0.0-dev-0", "0.0.0-dev-007", "0.0.0-dev-1.2", "0.0.0-dev-1+b", "0.0.0-dev-1-rc", "0.0.0-dev-", "v0.0.0-dev-1", "1.0.0-dev-1", "0.1.0", `0.0.0-dev-${DEV_NUMBER_MAX + 1}`]) {
    assert.equal(parseDevVersion(bad), null, bad);
  }
  assert.equal(devVersion(9, true), "0.0.0-dev-9-test");
  assert.equal(devTag(9), "dev-9");
});

test("the change line is one harmless line", () => {
  assert.equal(cleanChange("  a\r\nb\tc\u2028d\u0000e\u001b[31m \u202eevil\u200b "), "a b c de[31m evil");
  assert.equal(cleanChange("fix: $(rm -rf /) ::set-output name=x::y"), "fix: $(rm -rf /) ::set-output name=x::y", "text, left as text");
  const long = cleanChange("x".repeat(300));
  assert.equal([...long].length, 100);
  assert.ok(long.endsWith("…"));
  assert.equal(cleanChange("\u202e\u200b\n"), "");
});

function repository(): string {
  const dir = fresh("repo");
  git(dir, "init", "-q", "-b", "master");
  return dir;
}
const commit = (dir: string, subject: string) => {
  git(dir, "commit", "-q", "--allow-empty", "-m", subject);
  return git(dir, "rev-parse", "HEAD");
};

function version(dir: string, args: readonly string[], env: Readonly<Record<string, string>> = {}) {
  const r = node("version.ts", [...args, "--master", "master"], env, dir);
  const values = new Map(r.stdout.split("\n").filter((l) => l !== "").map((l) => [l.slice(0, l.indexOf("=")), l.slice(l.indexOf("=") + 1)] as const));
  return { ...r, values };
}
const at = (dir: string, ref: string) => git(dir, "checkout", "-q", "--detach", ref);
const numberAt = (dir: string, ref: string, mode: "--channel" | "--test") => {
  at(dir, ref);
  const r = version(dir, [mode]);
  assert.equal(r.status, 0, r.stderr);
  return Number(r.values.get("number"));
};

test("numbering: master's first-parent count, the same whatever master does later", { skip: !has("git") }, () => {
  const dir = repository();
  commit(dir, "one");
  const second = commit(dir, "two");
  git(dir, "checkout", "-q", "-b", "feature");
  commit(dir, "f1");
  const feature = commit(dir, "f2");
  git(dir, "checkout", "-q", "master");
  git(dir, "merge", "-q", "--no-ff", "-m", "three (merge)", "feature");
  const merge = git(dir, "rev-parse", "HEAD");
  assert.equal(numberAt(dir, second, "--channel"), 2);
  assert.equal(numberAt(dir, merge, "--channel"), 3, "a merge counts once");
  git(dir, "checkout", "-q", "master");
  commit(dir, "four");
  assert.equal(numberAt(dir, second, "--channel"), 2);
  assert.equal(numberAt(dir, merge, "--channel"), 3);
  assert.equal(numberAt(dir, "master", "--channel"), 4);
  assert.deepEqual([version(dir, ["--channel"]).values.get("version"), version(dir, ["--channel"]).values.get("tag"), version(dir, ["--channel"]).values.get("test")], ["0.0.0-dev-4", "dev-4", "false"]);
  at(dir, feature);
  const refused = version(dir, ["--channel"]);
  assert.equal(refused.status, 1, "a merged branch's commit isn't a master commit");
  assert.match(refused.stderr, /isn't a commit of master/);
});

test("numbering: a test build gets the next merge's number, never more", { skip: !has("git") }, () => {
  const dir = repository();
  commit(dir, "one");
  const second = commit(dir, "two");
  commit(dir, "three");
  git(dir, "checkout", "-q", "-b", "behind", second);
  for (let i = 0; i < 20; i++) commit(dir, `b${i}`);
  assert.equal(numberAt(dir, "behind", "--test"), 3, "a branch with 20 commits, behind master");
  at(dir, "master");
  git(dir, "merge", "-q", "--no-ff", "-m", "Merge pull request", "behind");
  const prMerge = git(dir, "rev-parse", "HEAD");
  assert.equal(numberAt(dir, prMerge, "--test"), 4, "a pull request's merge commit");
  git(dir, "checkout", "-q", "-b", "updated", "behind");
  git(dir, "merge", "-q", "--no-ff", "-m", "master into the branch", "master");
  assert.equal(numberAt(dir, "updated", "--test"), 4, "a branch that merged master");
  assert.equal(numberAt(dir, "master", "--test"), 4, "master itself, while publishing is off");
  at(dir, "behind");
  assert.equal(version(dir, ["--channel"]).status, 1, "not on master");
});

test("version.ts: a shallow clone is refused, not miscounted", { skip: !has("git") }, () => {
  const origin = repository();
  commit(origin, "one");
  commit(origin, "two");
  const dir = join(fresh("shallow"), "clone");
  git(origin, "clone", "-q", "--depth", "1", `file://${origin}`, dir);
  const r = node("version.ts", ["--channel"], {}, dir);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /shallow.*fetch-depth: 0/);
  assert.equal(r.stdout, "");
});

test("version.ts: the change is the subject, or CHANGE for a test build, cleaned", { skip: !has("git") }, () => {
  const dir = repository();
  const made = commit(dir, "feat: a \u202ething ::set-output name=number::999");
  let r = version(dir, ["--channel"], { CHANGE: "ignored" });
  assert.equal(r.values.get("change"), "feat: a thing ::set-output name=number::999");
  assert.equal(r.values.get("number"), "1");
  assert.equal(r.values.get("commit"), made);
  const output = join(fresh("output"), "out");
  r = version(dir, ["--test"], { CHANGE: "my branch\nnumber=999\r\n$(true)", GITHUB_OUTPUT: output });
  assert.equal(r.stdout.trimEnd().split("\n").length, 6, "no line of its own");
  assert.equal(r.values.get("change"), "my branch number=999 $(true)");
  assert.equal(r.values.get("version"), "0.0.0-dev-2-test");
  assert.equal(readFileSync(output, "utf8"), r.stdout);
  assert.equal(version(dir, ["--test"]).values.get("change"), "feat: a thing ::set-output name=number::999", "HEAD's subject without CHANGE");
  assert.equal(version(dir, ["--test"], { CHANGE: "\u200b" }).values.get("change"), made.slice(0, 7), "never empty");
  assert.equal(version(dir, ["--channel", "--test"]).status, 1);
});

// ── stamp.ts ─────────────────────────────────────────────────────────────────────────────────

const MANIFEST = '[workspace]\nmembers = ["a", "b"]\n\n[workspace.package]\nversion = "0.0.1"\nedition = "2024"\n\n[workspace.dependencies]\nx = { version = "0.0.1" }\n';
const LOCK = [
  '[[package]]\nname = "a"\nversion = "0.0.1"\ndependencies = [\n "b 0.0.1",\n "b 0.0.1 (registry+https://example.invalid/index)",\n]\n\n',
  '[[package]]\nname = "b"\nversion = "0.0.1"\n\n',
  '[[package]]\nname = "b"\nversion = "0.0.1"\nsource = "registry+https://example.invalid/index"\n',
].join("");

test("stamp.ts: the workspace's version, and only the workspace's packages", () => {
  for (const eol of ["\n", "\r\n"]) {
    const dir = fresh("stamp");
    writeFileSync(join(dir, "Cargo.toml"), MANIFEST.replaceAll("\n", eol));
    writeFileSync(join(dir, "Cargo.lock"), LOCK.replaceAll("\n", eol));
    const r = node("stamp.ts", ["0.0.0-dev-7"], {}, dir);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, /0\.0\.1 -> 0\.0\.0-dev-7/);
    assert.match(r.stdout, /Cargo\.lock: a, b/);
    assert.equal(readFileSync(join(dir, "Cargo.toml"), "utf8"), MANIFEST.replace('[workspace.package]\nversion = "0.0.1"', '[workspace.package]\nversion = "0.0.0-dev-7"').replaceAll("\n", eol));
    const expected = LOCK.replace('name = "a"\nversion = "0.0.1"', 'name = "a"\nversion = "0.0.0-dev-7"')
      .replace('"b 0.0.1",', '"b 0.0.0-dev-7",')
      .replace('name = "b"\nversion = "0.0.1"', 'name = "b"\nversion = "0.0.0-dev-7"');
    assert.equal(readFileSync(join(dir, "Cargo.lock"), "utf8"), expected.replaceAll("\n", eol));
  }
});

test("stamp.ts: this workspace's own files", () => {
  const dir = fresh("stamp-repo");
  for (const file of ["Cargo.toml", "Cargo.lock"]) writeFileSync(join(dir, file), readFileSync(join(root, file)));
  const r = node("stamp.ts", ["0.0.0-dev-7-test"], {}, dir);
  assert.equal(r.status, 0, r.stderr);
  const local = readFileSync(join(dir, "Cargo.lock"), "utf8").split("[[package]]").slice(1).filter((e) => !/^source = /m.test(e));
  assert.ok(local.length > 1);
  assert.ok(local.every((e) => /^version = "0\.0\.0-dev-7-test"$/m.test(e)), "every package of the workspace");
});

test("stamp.ts: dev versions only, and nothing is written when it can't", () => {
  const dir = fresh("stamp-refused");
  writeFileSync(join(dir, "Cargo.toml"), MANIFEST);
  writeFileSync(join(dir, "Cargo.lock"), LOCK);
  for (const bad of ["0.1.0", "0.0.0-dev-0", "0.0.0-dev-1.2", ""]) {
    const r = node("stamp.ts", [bad], {}, dir);
    assert.equal(r.status, 1, bad);
    assert.match(r.stderr, /isn't a dev version/);
  }
  writeFileSync(join(dir, "Cargo.lock"), LOCK.replaceAll('version = "0.0.1"', 'version = "0.0.2"'));
  assert.match(node("stamp.ts", ["0.0.0-dev-7"], {}, dir).stderr, /no workspace package at 0\.0\.1/);
  assert.equal(readFileSync(join(dir, "Cargo.toml"), "utf8"), MANIFEST);
});

// ── state.ts ─────────────────────────────────────────────────────────────────────────────────

const COMMIT = "a".repeat(40);
const OTHER = "b".repeat(40);

/** Build 5, published from commit `of`. */
const made = (of: string): Release => ({ tag: "dev-5", commit: of });

test("state.ts: build, skip or refuse, from what GitHub has", () => {
  const state = (options: Options) => node("state.ts", ["--number", "5", "--commit", COMMIT], { GH_STUB: github(options).dir });
  const decides = (options: Options, wanted: boolean, why: RegExp) => {
    const r = state(options);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, new RegExp(`^build=${wanted}\nwhy=`));
    assert.match(r.stdout, why);
  };
  const refuses = (options: Options, why: RegExp) => {
    const r = state(options);
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, why);
    assert.equal(r.stdout, "");
  };
  decides({}, true, /isn't published yet/);
  decides({ devPointer: "4\n" }, true, /isn't published yet/);
  decides({ releases: [{ tag: "dev-5", draft: true }] }, true, /isn't published yet/);
  decides({ devPointer: "5\n", releases: [made(COMMIT)] }, false, /already published/);
  decides({ devPointer: "9\n" }, false, /superseded/);
  decides({ devPointer: "9\n", releases: [made(COMMIT)] }, false, /superseded/);
  refuses({ devPointer: "5\n", releases: [made(OTHER)] }, /was published from b{40}/);
  refuses({ releases: [made(COMMIT)] }, /doesn't point at it \(it is at nothing yet\)/);
  refuses({ devPointer: "4\n", releases: [made(COMMIT)] }, /doesn't point at it \(it is at dev-4\)/);
  refuses({ devPointer: "junk\n" }, /isn't a build number/);
  refuses({ failures: { "contents/latest": "Bad Gateway (HTTP 502)" } }, /HTTP 502/);
  refuses({ failures: { "releases/tags": "Bad Gateway (HTTP 502)" } }, /HTTP 502/);
});

// ── ci-passed.ts ─────────────────────────────────────────────────────────────────────────────

const ci = (conclusion: string | null, extra: Partial<WorkflowRun> = {}): WorkflowRun => ({
  head_sha: COMMIT,
  head_branch: "master",
  event: "push",
  status: conclusion === null ? "in_progress" : "completed",
  conclusion,
  html_url: `https://example.invalid/runs/${conclusion ?? "running"}`,
  created_at: "2026-01-01T00:00:00Z",
  run_number: 1,
  ...extra,
});

test("ci-passed.ts: only a successful newest run passes", () => {
  const passed = (runs: NonNullable<Options["runs"]>, env: Record<string, string> = {}, failures: Record<string, string> = {}) =>
    node("ci-passed.ts", [], { COMMIT, GH_STUB: github({ runs, failures }).dir, CI_PASSED_POLL_MS: "10", ...env });
  let r = passed([[ci("success")]]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /CI passed/);
  r = passed([[], [], [ci(null, { status: "queued" })], [ci(null)], [ci("success")]]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /waiting for CI/);
  for (const conclusion of ["failure", "cancelled", "timed_out", "skipped"]) {
    r = passed([[ci(conclusion)]]);
    assert.equal(r.status, 1, conclusion);
    assert.match(r.stderr, new RegExp(`ended ${conclusion}.*https://example\\.invalid/runs/${conclusion}.*re-run`));
  }
  const later = { created_at: "2026-01-02T00:00:00Z", run_number: 2 };
  assert.equal(passed([[ci("success", later), ci("failure")]]).status, 0, "the newest decides");
  assert.equal(passed([[ci("success"), ci("failure", later)]]).status, 1);
  r = passed([[ci("success", { head_sha: OTHER }), ci("success", { event: "pull_request" })]], { CI_PASSED_APPEAR_MS: "1" });
  assert.equal(r.status, 1, "another commit's run, or a pull request's, isn't this one");
  assert.match(r.stderr, /no CI run/);
  r = passed([[ci(null)]], { CI_PASSED_LIMIT_MS: "1" });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /still in_progress/);
  r = passed([[ci("success")]], {}, { "actions/workflows": "Bad Gateway (HTTP 502)" });
  assert.equal(r.status, 1, "an outage is never a pass");
  assert.match(r.stderr, /HTTP 502/);
});

test("ci-passed.ts: a few failed reads are waited out, a lasting outage fails", () => {
  const down = "Bad Gateway (HTTP 502)";
  const wait = (runs: NonNullable<Options["runs"]>, env: Record<string, string> = {}) => {
    const gh = github({ runs });
    return { gh, ...node("ci-passed.ts", [], { COMMIT, GH_STUB: gh.dir, CI_PASSED_POLL_MS: "10", ...env }) };
  };
  const streaks = wait([down, down, [ci(null)], down, [ci("success")]]);
  assert.equal(streaks.status, 0, streaks.stderr);
  assert.equal(streaks.stdout.match(/trying again/g)?.length, 2, "said once for each streak");

  const nine = Array.from({ length: 9 }, () => down);
  assert.equal(wait([...nine, [ci(null)], ...nine, [ci("success")]]).status, 0, "only failures in a row count");

  const lasting = wait([down]);
  assert.equal(lasting.status, 1);
  assert.match(lasting.stderr, /10 in a row.*isn't a pass.*HTTP 502/);
  assert.equal(lasting.gh.calls().length, 10);

  const late = wait([down], { CI_PASSED_LIMIT_MS: "1" });
  assert.equal(late.status, 1, "the time limit holds through errors too");
  assert.match(late.stderr, /HTTP 502/);
  assert.equal(late.gh.calls().length, 1);
});

// ── publish.sh ───────────────────────────────────────────────────────────────────────────────

/** Ed25519, as the app reads: minisign 2 makes another kind unless asked (`-E`). */
const ed25519 = has("minisign") && spawnSync("minisign", ["-h"], { encoding: "utf8" }).stdout.includes("-E") ? ["-E"] : [];

function keypair(passphrase = "") {
  const dir = fresh("key");
  const pub = join(dir, "key.pub");
  const key = join(dir, "key.key");
  const args = ["-G", ...ed25519, ...(passphrase === "" ? ["-W"] : []), "-p", pub, "-s", key];
  const r = spawnSync("minisign", args, { encoding: "utf8", input: `${passphrase}\n${passphrase}\n` });
  assert.equal(r.status, 0, r.stderr);
  return { pub: readFileSync(pub, "utf8").trim().split("\n").at(-1) ?? "", key };
}

const NAMES = [
  "ghost-tv-0.0.0-dev-7-x86_64.AppImage",
  "ghost-tv-0.0.0-dev-7-windows-x86_64.zip",
  "ghost-tv-0.0.0-dev-7-windows-x86_64-setup.exe",
  "THIRD_PARTY_NOTICES.md",
  "THIRD_PARTY_NOTICES-windows.md",
  "ghost-tv-sources.tar",
  "runtime-windows-x64-sources.tar",
  "yt-dlp-2026.01.01.tar.gz",
];
const ASSETS = [...NAMES, "dev.json", "dev.json.minisig", "SHA256SUMS"].toSorted();

function build() {
  const dir = fresh("build");
  for (const name of NAMES) writeFileSync(join(dir, name), `the bytes of ${name}\n`);
  const sums = join(fresh("sums"), "built.sums");
  writeFileSync(sums, NAMES.map((name) => `${sha(join(dir, name))}  ${name}\n`).join(""));
  return { dir, sums };
}

function bare(): string {
  const dir = fresh("remote");
  git(dir, "init", "-q", "--bare");
  return dir;
}
const pointed = (remote: string) => run("git", ["--git-dir", remote, "show", "dev-channel:latest"]).stdout;
const movePointer = (remote: string, n: number) => {
  const r = run(join(here, "..", "release", "pointer.sh"), [String(n)], { BRANCH: "dev-channel", RELEASE: `dev-${n}`, MESSAGE: `dev-channel: build ${n}`, REMOTE: remote });
  assert.equal(r.status, 0, r.stdout + r.stderr);
};

/** A stand-in GitHub with a stable release, the pointer's remote, a build and a key. */
function world(options: Options = {}, passphrase = "") {
  const remote = bare();
  const stable: Release = { tag: "v0.1.0", prerelease: false };
  const gh = github({ remote, latest: "v0.1.0", ...options, releases: [stable, ...(options.releases ?? [])] });
  const { dir, sums } = build();
  const key = keypair(passphrase);
  const publish = (env: Record<string, string> = {}) =>
    run(join(here, "publish.sh"), [dir], { GH_STUB: gh.dir, REMOTE: remote, NUMBER: "7", COMMIT, CHANGE: "feat: it", BUILT_SUMS: sums, PUBKEY: key.pub, SIGNING_KEY_FILE: key.key, SIGNING_PASSWORD: passphrase, ...env });
  return { gh, remote, dir, sums, key, publish };
}

const dev7 = (gh: World) => gh.state().releases.filter((r) => r.tag_name === "dev-7");
const writes = (calls: readonly string[]) => calls.filter((c) => /-X (POST|PATCH|DELETE)/.test(c));
const assetNames = (gh: World) => (dev7(gh)[0]?.assets ?? []).map((a) => a.name).toSorted();
function asset(gh: World, name: string): string {
  const [release] = dev7(gh);
  assert.ok(release !== undefined);
  return assetPath(gh, release, name);
}

test("publish.sh: a complete, checked release before the pointer names it", { skip: !publishing }, () => {
  const w = world({}, "correct horse");
  const atPush = join(fresh("at-push"), "state.json");
  writeFileSync(join(w.remote, "hooks", "pre-receive"), `#!/bin/sh\ncp '${join(w.gh.dir, "state.json")}' '${atPush}'\n`);
  chmodSync(join(w.remote, "hooks", "pre-receive"), 0o755);
  const hostile = "@everyone <!-- x --> [a](https://example.invalid) $(touch owned)";
  const r = w.publish({ CHANGE: hostile });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.ok(![r.stdout, r.stderr, ...w.gh.calls()].some((t) => t.includes("correct horse")), "the password is in no output or command line");

  const then: { readonly releases: ReadonlyArray<{ readonly tag_name: string; readonly draft: boolean; readonly assets: readonly unknown[] }> } = JSON.parse(readFileSync(atPush, "utf8"));
  const whenPushed = then.releases.find((x) => x.tag_name === "dev-7");
  assert.deepEqual([whenPushed?.draft, whenPushed?.assets.length], [false, ASSETS.length], "published and complete when the pointer moved");

  const [release] = dev7(w.gh);
  assert.deepEqual([release?.draft, release?.prerelease, release?.make_latest, release?.name, release?.target_commitish], [false, true, "false", "0.0.0-dev-7", COMMIT]);
  assert.equal(w.gh.state().latest, "v0.1.0");
  assert.deepEqual(assetNames(w.gh), ASSETS);
  assert.equal(pointed(w.remote), "7\n");
  assert.equal(run("minisign", ["-V", "-H", "-P", w.key.pub, "-m", asset(w.gh, "dev.json"), "-x", asset(w.gh, "dev.json.minisig")]).status, 0);
  assert.match(readFileSync(asset(w.gh, "dev.json.minisig"), "utf8"), /^trusted comment: ghost-tv 0\.0\.0-dev-7 dev$/m);
  const feed: { readonly channel: string; readonly version: string } = JSON.parse(readFileSync(asset(w.gh, "dev.json"), "utf8"));
  assert.deepEqual([feed.channel, feed.version], ["dev", "0.0.0-dev-7"]);
  for (const line of readFileSync(asset(w.gh, "SHA256SUMS"), "utf8").trimEnd().split("\n")) {
    assert.equal(sha(asset(w.gh, line.slice(66))), line.slice(0, 64), line);
  }
  const notes = release?.body ?? "";
  assert.ok(notes.includes(`\n\n    ${hostile}\n\n`), "the title only inside a code block");
  assert.equal(notes.split(hostile).length, 2, "and nowhere else");
  assert.ok(notes.includes(COMMIT));
  assert.match(notes, /ghost-tv-0\.0\.0-dev-7-x86_64\.AppImage/);
  assert.match(notes, /ghost-tv-0\.0\.0-dev-7-windows-x86_64-setup\.exe/);
  assert.match(notes, /blob\/master\/docs\/dev-channel\.md/);
  assert.match(notes, /<!-- ghost-tv-dev-channel -->/);
  assert.ok(!existsSync(join(scratch, "owned")));
});

test("publish.sh: a minisign that leaves the password unread still signs", { skip: !publishing }, () => {
  const w = world();
  const real = run("sh", ["-c", "command -v minisign"]).stdout.trim();
  const shim = fresh("minisign-unread");
  writeFileSync(join(shim, "minisign"), `#!/bin/sh\ncase " $* " in *" -S "*) exec < /dev/null; sleep 0.2 ;; esac\nexec '${real}' "$@"\n`);
  chmodSync(join(shim, "minisign"), 0o755);
  // More than a pipe holds, so a separate writer is still writing when stdin closes, every time.
  const r = w.publish({ PATH: `${shim}:${clean["PATH"] ?? ""}`, SIGNING_PASSWORD: "x".repeat(100_000) });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(pointed(w.remote), "7\n");
});

test("publish.sh: run again it changes nothing and keeps the published signature", { skip: !publishing }, () => {
  const w = world();
  // The first signature differs from any signed again, as minisign's own may.
  const real = run("sh", ["-c", "command -v minisign"]).stdout.trim();
  const shim = fresh("minisign-shim");
  writeFileSync(join(shim, "minisign"), `#!/bin/sh\ncase " $* " in *" -S "*) exec '${real}' -c 'the first run' "$@" ;; esac\nexec '${real}' "$@"\n`);
  chmodSync(join(shim, "minisign"), 0o755);
  let r = w.publish({ PATH: `${shim}:${clean["PATH"] ?? ""}` });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const signature = readFileSync(asset(w.gh, "dev.json.minisig"), "utf8");
  assert.match(signature, /the first run/);
  const calls = w.gh.calls().length;
  r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /already published with exactly these files/);
  assert.deepEqual(writes(w.gh.calls().slice(calls)), []);
  assert.equal(readFileSync(asset(w.gh, "dev.json.minisig"), "utf8"), signature);
});

test("publish.sh: whatever step fails, running it again finishes the job", { skip: !publishing }, () => {
  const steps = [
    ["listing the releases", "releases?per_page", /GitHub refused --paginate repos\/.*releases\?per_page=100/],
    ["comparing the workflows", "contents/.github", /couldn't read \.github\/workflows/],
    ["creating the draft", `POST repos/${REPO}/releases`, /GitHub refused -X POST repos\/[^ ]*\/releases /],
    ["an upload", "assets?name=dev.json", /GitHub refused -X POST .*assets\?name=dev\.json/],
    ["publishing", "PATCH ", /GitHub refused -X PATCH repos\/[^ ]*\/releases\/\d+/],
    ["the checks after publishing", "releases/latest", /couldn't read the latest release/],
  ] as const;
  for (const [why, call, named] of steps) {
    const w = world({ failures: { [call]: "Bad Gateway (HTTP 502)" } });
    let r = w.publish();
    assert.equal(r.status, 1, why);
    assert.match(r.stderr, named, why);
    assert.match(r.stderr, /HTTP 502/, why);
    assert.equal(pointed(w.remote), "", `${why}: the pointer doesn't move`);
    patch(w.gh, { failures: {} });
    r = w.publish();
    assert.equal(r.status, 0, `${why}: ${r.stdout}${r.stderr}`);
    assert.equal(dev7(w.gh).length, 1, why);
    assert.deepEqual(assetNames(w.gh), ASSETS, why);
    assert.equal(pointed(w.remote), "7\n", why);
  }
  const w = world();
  const hook = join(w.remote, "hooks", "pre-receive");
  writeFileSync(hook, "#!/bin/sh\nexit 1\n");
  chmodSync(hook, 0o755);
  let r = w.publish();
  assert.equal(r.status, 1);
  assert.match(r.stderr, /the push to dev-channel was refused/);
  rmSync(hook);
  r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(pointed(w.remote), "7\n");
});

/** GitHub's reads after a write, each kind behind for this many of them; prerelease.sh reads up to 6 times. */
const LAGS = { listing: 99, tag: 3, id: 3 };

test("publish.sh: a list of releases that doesn't show the new draft yet is no obstacle", { skip: !publishing }, () => {
  const w = world({ lag: { listing: 99 } });
  const r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(r.stderr.includes("jq:"), false, r.stderr);
  assert.equal(dev7(w.gh).length, 1, "one draft, and it's the one published");
  assert.equal(dev7(w.gh)[0]?.draft, false);
  assert.deepEqual(assetNames(w.gh), ASSETS);
  assert.equal(pointed(w.remote), "7\n");
});

test("publish.sh: reads that lag every write are read again until they show it", { skip: !publishing }, () => {
  const w = world({ lag: LAGS });
  const r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.deepEqual(assetNames(w.gh), ASSETS);
  assert.equal(pointed(w.remote), "7\n");
  const calls = w.gh.calls();
  assert.equal(calls.filter((c) => c.endsWith("releases/tags/dev-7")).length, 1 + LAGS.tag + 1, "once before, then until it shows");
  assert.equal(calls.filter((c) => /^api repos\/.*\/releases\/\d+$/.test(c)).length, LAGS.id + 1);
});

test("publish.sh: files the draft doesn't show yet are waited for", { skip: !publishing }, () => {
  // An earlier attempt's draft: the reads after the uploads still show it with only its old file.
  const w = world({ releases: [{ tag: "dev-7", draft: true, assets: [{ name: "old.zip", body: "old" }] }], lag: { id: 3 } });
  const r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(w.gh.calls().filter((c) => /^api repos\/.*\/releases\/\d+$/.test(c)).length, 1 + 3 + 1, "once before, then until it shows them");
  assert.equal(dev7(w.gh).length, 1);
  assert.deepEqual(assetNames(w.gh), ASSETS);
  assert.equal(pointed(w.remote), "7\n");
});

test("publish.sh: a read that never catches up stops, says what is left, and a later run finishes", { skip: !publishing }, () => {
  const cases = [
    [{ id: 99 }, /no longer shows the draft dev-7 \(release \d+\).*nothing was published/, true],
    [{ tag: 99 }, /dev-7 was published \(release \d+\), but GitHub doesn't show it under its tag yet\. Nothing points at it yet/, false],
  ] as const;
  for (const [lag, why, draft] of cases) {
    const w = world({ lag });
    let r = w.publish();
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, why);
    assert.equal(dev7(w.gh)[0]?.draft, draft);
    assert.equal(pointed(w.remote), "", "the pointer doesn't move");
    patch(w.gh, { lag: {} });
    r = w.publish();
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.equal(dev7(w.gh).length, 1);
    assert.deepEqual(assetNames(w.gh), ASSETS);
    assert.equal(pointed(w.remote), "7\n");
  }
});

test("publish.sh: an answer without a release or an id stops it, saying what is left", { skip: !publishing }, () => {
  const create = `POST repos/${REPO}/releases`;
  const draft: Release = { tag: "dev-7", draft: true };
  const cases: ReadonlyArray<readonly [string, string, string, RegExp, (readonly Release[])?]> = [
    ["creating: null", create, "null", /answer to creating the draft isn't the release dev-7 \(it begins 'null'\)\. An empty draft dev-7 may be left/],
    ["creating: nothing", create, "", /An empty draft dev-7 may be left; nothing was published/],
    ["creating: no id", create, '{"tag_name":"dev-7","draft":true,"assets":[]}', /An empty draft dev-7 may be left/],
    ["creating: another release", create, '{"id":5,"tag_name":"dev-8","draft":true,"assets":[]}', /isn't the release dev-7/],
    ["the list: null", "releases?per_page", "null", /list of releases can't be read .*nothing was changed/],
    ["the list: nothing", "releases?per_page", "", /list of releases can't be read .*nothing was changed/],
    ["the list: an id of null", "releases?per_page", '[{"id":null,"tag_name":"dev-7"}]', /list of releases can't be read .*nothing was changed/],
    ["the tags: null", "git/matching-refs", "null", /list of tags can't be read, so nothing was published/],
    ["the tags: nothing", "git/matching-refs", "", /list of tags can't be read, so nothing was published/],
    ["the draft found: null", `GET repos/${REPO}/releases/2`, "null", /answer for release 2 isn't the release dev-7.*Nothing was changed/, [draft]],
    ["reading the draft back: null", `GET repos/${REPO}/releases/2`, "null", /isn't the release dev-7.*dev-7 stays a draft, nothing was published/],
  ];
  for (const [what, call, answer, why, releases = []] of cases) {
    const w = world({ answers: { [call]: answer }, releases });
    const r = w.publish();
    assert.equal(r.status, 1, `${what}: ${r.stdout}`);
    assert.match(r.stderr, why, what);
    assert.ok(!r.stderr.includes("jq: error"), `${what}: ${r.stderr}`);
    assert.ok(!w.gh.calls().some((c) => c.includes("/null")), `${what}: no call names a null id`);
    assert.equal(pointed(w.remote), "", `${what}: the pointer doesn't move`);
    assert.ok(!w.gh.state().tags.includes("dev-7"), `${what}: nothing is published`);
    patch(w.gh, { answers: {} });
    assert.equal(w.publish().status, 0, `${what}: a later run finishes`);
    assert.equal(dev7(w.gh).length, 1, what);
  }
});

test("publish.sh: a published build whose tag gives a broken answer isn't pointed at", { skip: !publishing }, () => {
  // There is no such release to answer for until it's published.
  const w = world({ answers: { "releases/tags/dev-7": "null" } });
  let r = w.publish();
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stderr, /answer for the tag dev-7 isn't the release dev-7.*It was published as release \d+, but couldn't be checked\. Nothing points at it yet/);
  assert.equal(pointed(w.remote), "");

  const calls = w.gh.calls().length;
  r = w.publish();
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stderr, /answer for the published dev-7 lists no files; nothing was changed/);
  patch(w.gh, { answers: { "commits/tags/dev-7": "{}" } });
  r = w.publish();
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stderr, /answer for the tag dev-7 names no commit, so nothing was published/);
  assert.deepEqual(writes(w.gh.calls().slice(calls)), []);

  patch(w.gh, { answers: {} });
  r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(pointed(w.remote), "7\n");
});

test("pointer.sh: a branch that doesn't show the push yet is read again, and one that never does fails", { skip: !has("git") }, () => {
  const real = run("sh", ["-c", "command -v git"]).stdout.trim();
  // A git whose first <behind> looks at the remote after a push still see it as it was.
  const lagging = (behind: number, remote: string) => {
    const shim = fresh("git-lag");
    const left = join(shim, "left");
    const before = join(shim, "before");
    writeFileSync(
      join(shim, "git"),
      `#!/bin/sh
case " $* " in
  *" push "*) '${real}' ls-remote --heads '${remote}' dev-channel > '${before}'; '${real}' "$@" || exit; echo ${behind} > '${left}'; exit 0 ;;
  *" ls-remote "*) n=$(cat '${left}' 2>/dev/null || echo 0); if [ "$n" -gt 0 ]; then echo $((n - 1)) > '${left}'; cat '${before}'; exit 0; fi ;;
  *" fetch "*) if [ "$(cat '${left}' 2>/dev/null || echo 0)" -gt 0 ]; then exit 1; fi ;;
esac
exec '${real}' "$@"
`,
    );
    chmodSync(join(shim, "git"), 0o755);
    return `${shim}:${clean["PATH"] ?? ""}`;
  };
  const move = (remote: string, n: number, behind: number) =>
    run(join(here, "..", "release", "pointer.sh"), [String(n)], { BRANCH: "dev-channel", RELEASE: `dev-${n}`, MESSAGE: `build ${n}`, REMOTE: remote, PATH: lagging(behind, remote) });
  const remote = bare();
  for (const n of [5, 6]) {
    const r = move(remote, n, 3);
    assert.equal(r.status, 0, `${n === 5 ? "a new branch" : "one that moves"}: ${r.stdout}${r.stderr}`);
    assert.equal(pointed(remote), `${n}\n`);
  }
  const never = move(remote, 7, 99);
  assert.equal(never.status, 1);
  assert.match(never.stderr, /GitHub took the push of [0-9a-f]{40} to dev-channel, but still shows the branch at [0-9a-f]{40}\. The release dev-7 is published/);

  // A remote that can't be read is no lag: said as it is, and not tried again.
  const broken = fresh("git-broken");
  const log = join(broken, "reads");
  writeFileSync(
    join(broken, "git"),
    `#!/bin/sh
case " $* " in
  *" push "*) '${real}' "$@" || exit; : > '${log}'; exit 0 ;;
  *" ls-remote "*) if [ -f '${log}' ]; then echo read >> '${log}'; echo "fatal: Authentication failed" >&2; exit 128; fi ;;
esac
exec '${real}' "$@"
`,
  );
  chmodSync(join(broken, "git"), 0o755);
  const refused = run(join(here, "..", "release", "pointer.sh"), ["8"], { BRANCH: "dev-channel", RELEASE: "dev-8", MESSAGE: "build 8", REMOTE: remote, PATH: `${broken}:${clean["PATH"] ?? ""}` });
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /couldn't read .* after the push of [0-9a-f]{40} to dev-channel/);
  assert.equal(readFileSync(log, "utf8"), "read\n");
});

/** Master's workflows after a merge changed them. */
const MOVED = "2".repeat(40);

test("publish.sh: overtaken by a change of the workflows, it leaves nothing and succeeds", { skip: !publishing }, () => {
  const create = `POST repos/${REPO}/releases`;
  const cases: ReadonlyArray<readonly [string, Options]> = [
    ["before the draft", { workflows: MOVED }],
    ["master has no workflows left", { workflows: null }],
    ["a draft an earlier attempt left", { workflows: MOVED, releases: [{ tag: "dev-7", draft: true }] }],
    ["between the check and creating the draft", { merge: { before: create, workflows: MOVED } }],
    ["between the draft and publishing", { merge: { before: "assets?name=dev.json", workflows: MOVED } }],
    ["between the check and publishing", { merge: { before: "PATCH ", workflows: MOVED } }],
  ];
  for (const [when, options] of cases) {
    const w = world(options);
    movePointer(w.remote, 6);
    const r = w.publish();
    assert.equal(r.status, 0, `${when}: ${r.stdout}${r.stderr}`);
    assert.match(r.stdout, /a later merge changed the workflows.*the later merge's build carries this change/, when);
    assert.deepEqual(dev7(w.gh), [], `${when}: no draft left`);
    assert.ok(!w.gh.state().tags.includes("dev-7"), when);
    assert.equal(pointed(w.remote), "6\n", `${when}: the pointer stays`);
    if (when === "before the draft") assert.deepEqual(writes(w.gh.calls()), [], "nothing is created");
  }
});

test("publish.sh: workflows that don't differ, or an already published build, are no obstacle", { skip: !publishing }, () => {
  const none = world({ workflows: null, commitWorkflows: { [COMMIT]: null } });
  let r = none.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(pointed(none.remote), "7\n", "neither side has workflows");

  const w = world();
  assert.equal(w.publish().status, 0);
  patch(w.gh, { workflows: MOVED });
  r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /already published with exactly these files/);
});

test("publish.sh: a refusal that isn't about the workflows still fails", { skip: !publishing }, () => {
  const refusals = [
    [`POST repos/${REPO}/releases`, "Not Found (HTTP 404)"],
    ["PATCH ", "Resource not accessible by integration (HTTP 403)"],
  ] as const;
  for (const [call, answer] of refusals) {
    const w = world({ failures: { [call]: answer } });
    const r = w.publish();
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, /GitHub refused -X (POST|PATCH) /);
    assert.ok(r.stderr.includes(answer), r.stderr);
    assert.equal(pointed(w.remote), "");
  }
});

test("publish.sh: a build the channel is past publishes nothing", { skip: !publishing }, () => {
  const w = world();
  movePointer(w.remote, 9);
  const r = w.publish();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /superseded/);
  assert.deepEqual(writes(w.gh.calls()), []);
  assert.equal(pointed(w.remote), "9\n");
});

test("publish.sh: the pointer moved between the check and the push", { skip: !publishing }, () => {
  const real = run("sh", ["-c", "command -v git"]).stdout.trim();
  for (const [rival, left] of [[9, "9\n"], [6, "7\n"]] as const) {
    const w = world();
    movePointer(w.remote, 5);
    // A git that lets another publisher push just before this one's first push.
    const shim = fresh("git-shim");
    const done = join(shim, "done");
    writeFileSync(
      join(shim, "git"),
      `#!/bin/sh\ncase " $* " in *" push "*) if [ ! -e '${done}' ]; then : > '${done}'; PATH="${clean["PATH"] ?? ""}" BRANCH=dev-channel RELEASE=dev-${rival} MESSAGE=rival REMOTE='${w.remote}' '${join(here, "..", "release", "pointer.sh")}' ${rival} >/dev/null; fi ;; esac\nexec '${real}' "$@"\n`,
    );
    chmodSync(join(shim, "git"), 0o755);
    const r = w.publish({ PATH: `${shim}:${clean["PATH"] ?? ""}` });
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.ok(existsSync(done), "the race happened");
    assert.match(r.stdout, /refused; reading it again/);
    assert.equal(pointed(w.remote), left, `rival ${rival}`);
  }
});

test("pointer.sh: two publishers pushing at once leave the newer number", { skip: !has("git") }, async () => {
  const remote = bare();
  const push = (n: number) =>
    new Promise<number | null>((done) => {
      spawn(join(here, "..", "release", "pointer.sh"), [String(n)], { stdio: "ignore", env: { ...clean, BRANCH: "dev-channel", RELEASE: `dev-${n}`, MESSAGE: `build ${n}`, REMOTE: remote } }).on("close", done);
    });
  for (const [first, second] of [[2, 1], [3, 4], [6, 5]] as const) {
    assert.deepEqual(await Promise.all([push(first), push(second)]), [0, 0]);
    assert.equal(pointed(remote), `${Math.max(first, second)}\n`);
  }
});

test("publish.sh: another commit's or another build's dev-N is refused", { skip: !publishing }, () => {
  const other = world({ releases: [{ tag: "dev-7", commit: OTHER }] });
  let r = other.publish();
  assert.equal(r.status, 1);
  assert.match(r.stderr, /one number means one commit/);
  assert.deepEqual(writes(other.gh.calls()), []);
  assert.equal(pointed(other.remote), "");
  const files = world({ releases: [{ tag: "dev-7", commit: COMMIT, assets: [{ name: "dev.json", body: "{}" }] }] });
  r = files.publish();
  assert.equal(r.status, 1);
  assert.match(r.stderr, /already published with other files/);
  assert.deepEqual(writes(files.gh.calls()), []);
  assert.equal(pointed(files.remote), "");
});

test("publish.sh: a wrong key or a file the build didn't make stops it before anything is created", { skip: !publishing }, () => {
  const refuses = (env: (w: ReturnType<typeof world>) => Record<string, string>, why: RegExp, passphrase = "") => {
    const w = world({}, passphrase);
    const r = w.publish(env(w));
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, why);
    assert.deepEqual(writes(w.gh.calls()), []);
    assert.equal(pointed(w.remote), "");
  };
  refuses(() => ({ PUBKEY: keypair().pub }), /doesn't verify with GHOST_TV_DEV_PUBKEY/);
  refuses(() => ({ SIGNING_PASSWORD: "wrong" }), /couldn't be signed/, "right");
  refuses((w) => {
    writeFileSync(join(w.dir, NAMES[1] ?? ""), "swapped");
    return {};
  }, /isn't a file the build made/);
  refuses((w) => {
    rmSync(join(w.dir, "THIRD_PARTY_NOTICES.md"));
    return {};
  }, /lack a THIRD_PARTY_NOTICES/);
  refuses(() => ({ NUMBER: "07" }), /isn't a build number/);
  refuses(() => ({ COMMIT: "abc" }), /isn't a full commit hash/);
});

// ── prune.sh ─────────────────────────────────────────────────────────────────────────────────

const MARKER = "<!-- ghost-tv-dev-channel -->";

/** What's on the stand-in, by tag. */
const left = (gh: World) => gh.state().releases.map((r) => `${r.tag_name}${r.draft ? " draft" : ""}`).toSorted();

test("publish.sh: old builds deleted from a list and tags that lag are the right ones", { skip: !publishing }, () => {
  const old = Array.from({ length: 13 }, (_, i): Release => ({ tag: `dev-${i + 20}`, notes: MARKER, commit: OTHER }));
  const w = world({ releases: old, lag: { listing: 99, tag: 3, id: 3 } });
  movePointer(w.remote, 32);
  const r = w.publish({ NUMBER: "40" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const kept = [23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 40].map((n) => `dev-${n}`);
  assert.deepEqual(left(w.gh), [...kept, "v0.1.0"], "one too many, as the list doesn't show dev-40 yet; never one too few");
});

test("prune.sh: only old dev builds this made, never the pointed-at one or newer", { skip: !has("jq") }, () => {
  const mine = (n: number, extra: Partial<Release> = {}): Release => ({ tag: `dev-${n}`, notes: MARKER, ...extra });
  const releases: Release[] = [
    { tag: "dev-1", author: "someone", notes: MARKER },
    { tag: "dev-2", notes: "by hand" },
    mine(3, { prerelease: false }),
    ...Array.from({ length: 14 }, (_, i) => mine(i + 4)),
    mine(6, { draft: true }),
    mine(7, { draft: true, createdAt: new Date().toISOString().replace(/\.\d+/, "") }),
    { tag: "dev-8", draft: true },
    mine(30, { draft: true }),
    { tag: "dev-4-old", notes: MARKER },
    { tag: "tools-1" },
    { tag: "v0.1.0", prerelease: false },
  ];
  const expected = (gone: readonly string[]) => releases.map((r) => `${r.tag}${r.draft === true ? " draft" : ""}`).filter((name) => !gone.includes(name)).toSorted();
  const prune = (gh: World) => run(join(here, "prune.sh"), [], { GH_STUB: gh.dir });

  let gh = github({ devPointer: "17\n", releases });
  let r = prune(gh);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.deepEqual(left(gh), expected(["dev-4", "dev-5", "dev-6", "dev-7", "dev-6 draft"]), "the ten newest published stay");
  assert.ok(!gh.state().tags.includes("dev-4"), "with their tags");
  assert.ok(gh.state().tags.includes("dev-1"));
  r = prune(gh);
  assert.match(r.stdout, /nothing to delete/);

  gh = github({ devPointer: "5\n", releases });
  assert.equal(prune(gh).status, 0);
  assert.deepEqual(left(gh), expected(["dev-4"]), "the pointed-at build and newer stay");

  gh = github({ devPointer: "17\n", releases, failures: { "DELETE ": "Bad Gateway (HTTP 502)" } });
  r = prune(gh);
  assert.equal(r.status, 0, "the build is out");
  assert.match(r.stdout, /::warning::prune: couldn't delete/);
  assert.deepEqual(left(gh), expected([]));
  const unreadable: readonly Options[] = [{ releases }, { releases, devPointer: "junk" }, { releases, devPointer: "17", failures: { "GET repos": "Bad Gateway (HTTP 502)" } }];
  for (const options of unreadable) {
    gh = github(options);
    r = prune(gh);
    assert.equal(r.status, 0);
    assert.match(r.stdout, /::warning::/);
    assert.deepEqual(writes(gh.calls()), [], "nothing is deleted without the pointer");
  }
});

// ── rehearse.ts ──────────────────────────────────────────────────────────────────────────────

test("rehearse.ts: the whole publish, on a stand-in", { skip: !publishing }, () => {
  const { dir, sums } = build();
  const summary = join(fresh("summary"), "summary.md");
  const r = node("rehearse.ts", ["--files", dir, "--number", "40", "--commit", COMMIT, "--change", "feat: it", "--built-sums", sums], { GITHUB_STEP_SUMMARY: summary, GH_TOKEN: "ghs_never", PATH: process.env["PATH"] ?? "" });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /dev-40/);
  assert.match(r.stdout, /dev-39 finishing late publishes nothing/);
  assert.match(r.stdout, /dev-41, overtaken by a merge that changed the workflows/);
  assert.ok(!r.stdout.includes("Failed"));
  assert.equal(readFileSync(summary, "utf8"), r.stdout);
  assert.deepEqual(readdirSync(dir).toSorted(), [...NAMES].toSorted(), "the build's folder is left as it was");
});

// ── setup.sh ─────────────────────────────────────────────────────────────────────────────────

/** A `gh` for setup.sh: logs each call with what it got on stdin, and keeps the environment's rules. */
const SETUP_GH = String.raw`#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path");
const dir = process.env.SETUP_STUB, file = path.join(dir, "state.json"), args = process.argv.slice(2);
const s = JSON.parse(fs.readFileSync(file, "utf8"));
const stdin = args[0] === "secret" || args.includes("-") ? fs.readFileSync(0, "utf8") : "";
fs.appendFileSync(path.join(dir, "calls.log"), JSON.stringify({ args, stdin }) + "\n");
if (args[0] !== "api") process.exit(0);
const method = args.includes("-X") ? args[args.indexOf("-X") + 1] : "GET";
const endpoint = args.find((a) => a.startsWith("repos/"));
const last = endpoint.split("/").at(-1);
if (/\/(variables|secrets)\//.test(endpoint)) {
  if (!s.exists.includes(last)) { process.stderr.write("gh: Not Found (HTTP 404)\n"); process.exit(1); }
} else if (endpoint.includes("deployment-branch-policies")) {
  if (method === "DELETE") s.rules = s.rules.filter((r) => !r.startsWith(last + " "));
  else if (method === "POST") s.rules.push("9 branch master");
  else process.stdout.write(s.rules.join("\n") + "\n");
  fs.writeFileSync(file, JSON.stringify(s));
} else if (endpoint.endsWith("/environments/dev")) {
  if (method === "GET") process.stdout.write(s.policy + "\n");
} else process.stdout.write("true\n");
`;

interface Call {
  readonly args: readonly string[];
  readonly stdin: string;
}

/** A `minisign` without the slow key derivation, for cases where the keys themselves don't matter. */
const SETUP_MINISIGN = `#!/bin/sh
mode= pub= key= sig=
while [ $# -gt 0 ]; do
  case $1 in
    -h) echo -E; exit 0 ;;
    -G | -S) mode=$1 ;;
    -p) pub=$2 ;;
    -s) key=$2 ;;
    -x) sig=$2 ;;
  esac
  shift
done
[ -z "$mode" ] || cat > /dev/null
if [ "$mode" = -G ]; then
  printf 'untrusted comment: stand-in\\nRWstandin\\n' > "$pub"
  printf 'untrusted comment: stand-in\\nstand-in\\n' > "$key"
elif [ "$mode" = -S ]; then
  : > "$sig"
fi
`;

interface Repository {
  readonly exists?: readonly string[];
  readonly rules?: readonly string[];
  readonly policy?: string;
}

function setup(state: Repository = {}, keys: "real" | "stand-in" = "real") {
  const dir = fresh("setup");
  writeFileSync(join(dir, "gh"), SETUP_GH);
  chmodSync(join(dir, "gh"), 0o755);
  if (keys === "stand-in") {
    writeFileSync(join(dir, "minisign"), SETUP_MINISIGN);
    chmodSync(join(dir, "minisign"), 0o755);
  }
  writeFileSync(join(dir, "state.json"), JSON.stringify({ exists: [], rules: [], policy: "false true", ...state }));
  writeFileSync(join(dir, "calls.log"), "");
  const keep = join(dir, "keep");
  return {
    keep,
    run: (args: readonly string[]) => run(join(here, "setup.sh"), args, { SETUP_STUB: dir, PATH: `${dir}:${process.env["PATH"] ?? ""}` }),
    calls: (): Call[] => readFileSync(join(dir, "calls.log"), "utf8").split("\n").filter((l) => l !== "").map((l) => JSON.parse(l)),
  };
}

const settingUp = !(has("minisign") && has("openssl") && has("git"));
const line = (call: Call) => call.args.join(" ");

const uploads = (calls: readonly Call[]) => calls.filter((c) => c.args[0] === "secret" || c.args[0] === "variable");

test("setup.sh --dry-run changes nothing and makes no keys", () => {
  const s = setup();
  const r = s.run(["--dry-run", "--turn-on", "--keep", s.keep]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /nothing is changed/);
  assert.match(r.stdout, /Set GHOST_TV_DEV_PUBLISH=true/);
  assert.deepEqual(s.calls(), []);
  assert.ok(!existsSync(s.keep));
});

test("setup.sh: the branch rule before the secret, and no secret on a command line", { skip: settingUp }, () => {
  const s = setup();
  const r = s.run(["--keep", s.keep]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const kept = (name: string) => readFileSync(join(s.keep, name), "utf8");
  const calls = s.calls();
  const nth = (pattern: RegExp) => calls.findIndex((c) => pattern.test(line(c)));
  const secret = calls[nth(/secret set DEV_MINISIGN_SECRET_KEY -R quiet-ghost\/ghost-tv --env dev/)];
  const password = calls[nth(/secret set DEV_MINISIGN_PASSWORD .* --env dev/)];
  assert.equal(secret?.stdin, kept("dev.key"));
  assert.equal(password?.stdin, kept("dev.passphrase").trim());
  assert.ok(nth(/-X POST .*deployment-branch-policies -f name=master/) >= 0);
  assert.ok(nth(/-X POST .*deployment-branch-policies/) < nth(/secret set/), "the rule first");
  const hidden = [kept("dev.passphrase").trim(), kept("dev-spare.passphrase").trim(), kept("dev.key").split("\n")[1] ?? "", kept("dev-spare.key").split("\n")[1] ?? ""];
  for (const text of hidden) {
    assert.ok(text.length > 20);
    assert.ok(calls.every((c) => !line(c).includes(text)) && !r.stdout.includes(text) && !r.stderr.includes(text), "no secret on a command line or in the output");
  }
  const spare = [kept("dev-spare.key").split("\n")[1] ?? "", kept("dev-spare.passphrase").trim()];
  assert.ok(calls.every((c) => spare.every((text) => !c.stdin.includes(text))), "the spare's secret never goes to GitHub");
  assert.notEqual(kept("dev.passphrase"), kept("dev-spare.passphrase"));
  for (const [variable, file] of [["GHOST_TV_DEV_PUBKEY", "dev.pub"], ["GHOST_TV_DEV_PUBKEY_SPARE", "dev-spare.pub"]] as const) {
    assert.ok(nth(new RegExp(`variable set ${variable} -R quiet-ghost/ghost-tv --body `)) >= 0);
    assert.ok(calls.some((c) => c.args.includes(variable) && c.args.at(-1) === kept(file).split("\n")[1]));
  }
  assert.equal(nth(/GHOST_TV_DEV_PUBLISH -R .* --body/), -1, "publishing only with --turn-on");
});

test("setup.sh: refuses what exists, an open environment and a folder in the repository", { skip: settingUp }, () => {
  let s = setup({ exists: ["GHOST_TV_DEV_PUBKEY"] }, "stand-in");
  let r = s.run(["--keep", s.keep]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /GHOST_TV_DEV_PUBKEY exists already[\s\S]*--replace/);
  assert.deepEqual(uploads(s.calls()), []);
  assert.ok(!existsSync(s.keep));
  r = s.run(["--keep", s.keep, "--replace", "--turn-on"]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(uploads(s.calls()).at(-1)?.args.join(" "), "variable set GHOST_TV_DEV_PUBLISH -R quiet-ghost/ghost-tv --body true", "turned on last");

  const open: readonly Repository[] = [{ rules: ["1 branch *"] }, { policy: "true false" }];
  for (const state of open) {
    s = setup(state, "stand-in");
    r = s.run(["--keep", s.keep]);
    assert.equal(r.status, 1);
    assert.match(r.stderr, /signing key|no secret was stored/);
    assert.match(r.stderr, /stopped partway/);
    assert.deepEqual(uploads(s.calls()), []);
  }
  s = setup({}, "stand-in");
  r = s.run(["--keep", join(root, "keys-here")]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /inside the repository/);
  assert.ok(!existsSync(join(root, "keys-here")));
});

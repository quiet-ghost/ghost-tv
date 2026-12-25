import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { type Options, REPO, github as stubGithub, stubBin } from "../release/stub-github.ts";
import { CANNOT_AFFECT_UPDATING, affectsUpdating } from "./update-tests.ts";

const here = import.meta.dirname;
const root = join(here, "..", "..");
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-update-tests-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
let counter = 0;
const fresh = (name: string) => {
  const dir = join(scratch, `${name}-${counter++}`);
  mkdirSync(dir, { recursive: true });
  return dir;
};
const skip = spawnSync("git", ["--version"]).status !== 0;

const bin = stubBin(join(scratch, "bin"));
/** Nothing of the machine's git settings or token, and not the CI step's output files. */
const clean: NodeJS.ProcessEnv = { ...process.env, PATH: `${bin}:${process.env["PATH"] ?? ""}`, GH_REPO: REPO, GH_TOKEN: "", GITHUB_OUTPUT: "", GITHUB_STEP_SUMMARY: "", GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };

function git(cwd: string, ...args: readonly string[]): string {
  const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8", env: clean });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr}`);
  return r.stdout.trim();
}

/** Writes (or, with null, deletes) files and commits them; returns the commit. */
function commit(dir: string, files: Readonly<Record<string, string | null>>, message = "a change"): string {
  for (const [path, content] of Object.entries(files)) {
    if (content === null) {
      rmSync(join(dir, path));
    } else {
      mkdirSync(dirname(join(dir, path)), { recursive: true });
      writeFileSync(join(dir, path), content);
    }
  }
  git(dir, "add", "-A");
  git(dir, "commit", "-q", "--allow-empty", "-m", message);
  return git(dir, "rev-parse", "HEAD");
}

/** One squash merge's worth of branch, merged into master so it counts once. */
function merge(dir: string, files: Readonly<Record<string, string | null>>, message = "a change"): string {
  const branch = `branch-${counter++}`;
  git(dir, "checkout", "-q", "-b", branch);
  commit(dir, files, message);
  git(dir, "checkout", "-q", "master");
  git(dir, "merge", "-q", "--no-ff", "-m", `merge ${branch}`, branch);
  return git(dir, "rev-parse", "HEAD");
}

const RELEVANT = "crates/ghost-update/src/lib.rs";
const HARMLESS = "docs/notes.md";

/** Master with two commits; the second, number 2, is the published dev build. */
function repository() {
  const dir = fresh("repo");
  git(dir, "init", "-q", "-b", "master");
  commit(dir, { [RELEVANT]: "one\n", [HARMLESS]: "one\n" });
  return { dir, built: commit(dir, { [HARMLESS]: "two\n" }) };
}

/** GitHub with dev-`number` published from `of` and pointed at. */
const publishedAt = (of: string, number = 2, extra: Options = {}): Options => ({ devPointer: `${number}\n`, releases: [{ tag: `dev-${number}`, commit: of }], ...extra });

function script(cwd: string, args: readonly string[], options: Options = {}, env: Readonly<Record<string, string>> = {}) {
  const gh = stubGithub(join(scratch, `gh-${counter++}`), options);
  return spawnSync(process.execPath, [join(here, "update-tests.ts"), ...args], { cwd, encoding: "utf8", env: { ...clean, GH_STUB: gh.dir, ...env } });
}

function decides(r: ReturnType<typeof script>, run: boolean, why: RegExp): void {
  assert.equal(r.status, 0, r.stderr);
  const lines = r.stdout.split("\n");
  assert.equal(lines.length, 3, `two lines: ${JSON.stringify(r.stdout)}`);
  assert.equal(lines[0], `run=${run}`, r.stdout);
  assert.match(lines[1] ?? "", /^why=/);
  assert.match(lines[1] ?? "", why);
}

const channel = (dir: string, options: Options, env: Readonly<Record<string, string>> = {}) => script(dir, ["--commit", git(dir, "rev-parse", "HEAD"), "--channel"], options, env);
const testBuild = (dir: string, extra: readonly string[] = []) => script(dir, ["--commit", git(dir, "rev-parse", "HEAD"), "--test", "--master", "master", ...extra]);

test("nothing that affects updating since the last published build: skipped", { skip }, () => {
  const { dir, built } = repository();
  merge(dir, { [HARMLESS]: "three\n", "crates/ghost-player/src/lib.rs": "new\n" });
  decides(channel(dir, publishedAt(built)), false, /nothing since dev-2 can affect updating \(2 files changed\)/);
});

test("the very commit that's published has nothing to test", { skip }, () => {
  const { dir, built } = repository();
  decides(channel(dir, publishedAt(built)), false, /nothing since dev-2 .*\(0 files changed\)/);
});

test("a relevant change in the last commit runs them, and the reason names the first three", { skip }, () => {
  const { dir, built } = repository();
  merge(dir, { [RELEVANT]: "two\n" });
  decides(channel(dir, publishedAt(built)), true, /changed since dev-2: crates\/ghost-update\/src\/lib\.rs$/);
  merge(dir, { "a.rs": "", "b.rs": "", "c.rs": "", "d.rs": "" });
  decides(channel(dir, publishedAt(built)), true, /changed since dev-2: a\.rs, b\.rs, c\.rs and 2 more$/);
});

test("an older merge whose build never got out still counts, until a build of it is published", { skip }, () => {
  const { dir, built } = repository();
  const relevant = merge(dir, { [RELEVANT]: "two\n" });
  const harmless = merge(dir, { [HARMLESS]: "three\n" });
  assert.equal(git(dir, "rev-parse", "HEAD"), harmless);
  decides(channel(dir, publishedAt(built)), true, /ghost-update/);
  decides(channel(dir, publishedAt(relevant, 3)), false, /nothing since dev-3/);
});

test("a change that was undone since the published build doesn't count", { skip }, () => {
  const { dir, built } = repository();
  merge(dir, { [RELEVANT]: "two\n", "Cargo.toml": "new\n" });
  merge(dir, { [RELEVANT]: "one\n", "Cargo.toml": null });
  decides(channel(dir, publishedAt(built)), false, /nothing since dev-2/);
});

test("a file moved from a relevant place to a harmless one counts", { skip }, () => {
  const { dir } = repository();
  const built = commit(dir, { [RELEVANT]: "a line that stays the same\n".repeat(20) });
  git(dir, "mv", RELEVANT, "docs/lib.rs");
  commit(dir, {});
  decides(channel(dir, publishedAt(built, 3)), true, /crates\/ghost-update\/src\/lib\.rs$/);
});

test("a file's name stays inside the one line of the reason", { skip: skip || process.platform === "win32" }, () => {
  const { dir, built } = repository();
  merge(dir, { "new\nrun=false": "", "::set-output name=run::false": "", "long-\u202e\u001b[31m": "" });
  const output = join(fresh("output"), "out");
  const r = channel(dir, publishedAt(built), { GITHUB_OUTPUT: output });
  decides(r, true, /new run=false/);
  assert.ok(!r.stdout.includes("\u202e") && !r.stdout.includes("\u001b"));
  assert.equal(readFileSync(output, "utf8"), r.stdout);
  merge(dir, Object.fromEntries(Array.from({ length: 4 }, (_, i) => [`${i}${"x".repeat(200)}`, ""])));
  const long = channel(dir, publishedAt(built));
  decides(long, true, /and 4 more/);
  assert.ok(long.stdout.length < 500);
});

test("the first build runs them", { skip }, () => {
  const { dir } = repository();
  decides(channel(dir, {}), true, /first dev build/);
});

test("--force runs them without looking", { skip }, () => {
  const { dir, built } = repository();
  decides(script(dir, ["--commit", built, "--channel", "--force"], publishedAt(built)), true, /--force/);
  decides(script(dir, ["--commit", built, "--test", "--force"]), true, /--force/);
});

test("a commit message line asks for them, also in an earlier commit", { skip }, () => {
  for (const line of ["Update-tests: full", "  update-TESTS:  Full  ", "Update-tests: full\r"]) {
    const { dir, built } = repository();
    merge(dir, { [HARMLESS]: "three\n" }, `docs: a note\n\n${line}\n\nmore text`);
    merge(dir, { [HARMLESS]: "four\n" });
    decides(channel(dir, publishedAt(built)), true, /since dev-2 says Update-tests: full/);
  }
});

test("near misses of the commit message line don't ask", { skip }, () => {
  const { dir } = repository();
  // Before the published build, so it was asked and answered.
  const built = commit(dir, {}, "docs: x\n\nUpdate-tests: full");
  for (const message of ["docs: Update-tests: full", "docs: x\n\nsay Update-tests: full to run them", "docs: x\n\nUpdate-tests: full, please", "docs: x\n\nUpdate-tests: none", "docs: x\n\nUpdate-tests: fully", "docs: x\n\nUpdate-tests:\nfull"]) merge(dir, { [HARMLESS]: `${message}\n` }, message);
  decides(channel(dir, publishedAt(built, 3)), false, /nothing since dev-3/);
});

test("a published build that can't be established runs them, and says why", { skip }, () => {
  const { dir, built } = repository();
  git(dir, "checkout", "-q", "-b", "side", `${built}~1`);
  const side = commit(dir, { "side.rs": "" });
  git(dir, "checkout", "-q", "master");
  commit(dir, { [HARMLESS]: "three\n" });
  const bad = "Bad Gateway (HTTP 502)";
  const cases: ReadonlyArray<readonly [Options, RegExp]> = [
    [publishedAt(built, 2, { failures: { "contents/latest": bad } }), /last published dev build can't be read: .*HTTP 502\)$/],
    [{ devPointer: "junk\n" }, /can't be read: .*isn't a build number/],
    [{ devPointer: "2\n", tags: ["dev-2"] }, /dev-2, which the dev channel points at, isn't a published release/],
    [{ devPointer: "2\n", releases: [{ tag: "dev-2", commit: built, draft: true }] }, /isn't a published release/],
    [publishedAt(built, 2, { failures: { "releases/tags": bad } }), /release dev-2 can't be read: .*502/],
    [publishedAt(built, 2, { failures: { "commits/tags": bad } }), /commit of the tag dev-2 can't be read: .*502/],
    [publishedAt(built, 2, { answers: { "commits/tags": '{"sha":"master"}' } }), /no commit for the tag dev-2/],
    [publishedAt(built, 2, { answers: { "commits/tags": "<html>" } }), /can't be told/],
    [publishedAt("f".repeat(40)), /dev-2's commit fffffff isn't in this clone/],
    [publishedAt(side), /isn't an ancestor/],
    [publishedAt(built, 3), /dev-3 is on a commit with number 2, not 3/],
  ];
  for (const [options, why] of cases) decides(channel(dir, options), true, why);
  decides(channel(dir, publishedAt(built), { GH_REPO: "" }), true, /GH_REPO/);
});

test("a shallow clone can't tell", { skip }, () => {
  const { dir } = repository();
  git(dir, "checkout", "-q", "-b", "feature");
  commit(dir, { [HARMLESS]: "three\n" });
  const clone = join(fresh("shallow"), "clone");
  git(dir, "clone", "-q", "--depth", "2", "--branch", "feature", `file://${dir}`, clone);
  decides(script(clone, ["--commit", git(clone, "rev-parse", "HEAD"), "--test", "--master", "HEAD~1"]), true, /shallow/);
});

test("git failing to say what changed runs them", { skip }, () => {
  const { dir, built } = repository();
  commit(dir, { [HARMLESS]: "three\n" });
  const real = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
  const shim = fresh("git-shim");
  writeFileSync(join(shim, "git"), `#!/bin/sh\ncase "$1" in diff) echo 'fatal: bad object' >&2; exit 128 ;; esac\nexec '${real}' "$@"\n`);
  chmodSync(join(shim, "git"), 0o755);
  decides(channel(dir, publishedAt(built), { PATH: `${shim}:${clean["PATH"] ?? ""}` }), true, /what changed since dev-2 can't be read: fatal: bad object/);
});

test("--test compares with where the branch left master", { skip }, () => {
  const { dir } = repository();
  git(dir, "checkout", "-q", "-b", "feature");
  commit(dir, { [HARMLESS]: "branch\n" });
  git(dir, "checkout", "-q", "master");
  commit(dir, { [RELEVANT]: "master moved on\n" });
  git(dir, "checkout", "-q", "feature");
  decides(testBuild(dir), false, /nothing since [0-9a-f]{7} on master can affect updating \(1 file changed\)/);
  commit(dir, { [RELEVANT]: "branch\n" });
  decides(testBuild(dir), true, /changed since [0-9a-f]{7} on master: crates\/ghost-update/);
  decides(script(dir, ["--commit", git(dir, "rev-parse", "HEAD"), "--test"]), true, /no merge base with origin\/master/);
});

test("--test on master itself has nothing to compare, so runs them", { skip }, () => {
  const { dir } = repository();
  decides(testBuild(dir), true, /on master already/);
});

test("wrong arguments decide nothing", () => {
  const sha = "a".repeat(40);
  const wrong = [[], ["--channel"], ["--commit", sha], ["--commit", "abc", "--channel"], ["--commit", sha, "--channel", "--test"], ["--commit", sha, "--channel", "--master", "master"], ["--commit", sha, "--channel", "--forced"], ["--commit", sha, "--channel", "extra"]];
  for (const args of wrong) {
    const r = script(scratch, args);
    assert.equal(r.status, 1, args.join(" "));
    assert.equal(r.stdout, "");
    assert.match(r.stderr, /^::error::update-tests: .*Usage:/);
  }
});

// ── the list, against this repository's files ────────────────────────────────────────────────

const tracked = skip ? [] : execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }).split("\0").filter((path) => path !== "");

/** A second reading of the patterns, to hold the script's against. */
function covers(pattern: string, path: string): boolean {
  const [head = "", tail] = pattern.split(/\*+/);
  if (tail === undefined) return path === head;
  if (!path.startsWith(head) || !path.endsWith(tail)) return false;
  return pattern.includes("**") || !path.slice(head.length, path.length - tail.length).includes("/");
}

test("every pattern on the list matches a file of the repository, and only the list is skipped", { skip }, () => {
  assert.deepEqual(CANNOT_AFFECT_UPDATING.filter((pattern) => !tracked.some((path) => covers(pattern, path))), [], "patterns that match nothing");
  assert.deepEqual(
    tracked.filter((path) => !affectsUpdating(path)),
    tracked.filter((path) => CANNOT_AFFECT_UPDATING.some((pattern) => covers(pattern, path))),
  );
});

test("what an update is made of or relies on runs the tests", { skip }, () => {
  const folders = ["crates/ghost-update/", "crates/ghost-sys/", "apps/setup/", "crates/win-res/", "crates/ghost-kernel/", "crates/media-core/", "apps/desktop/src/build_info/", "apps/desktop/src/telemetry/", "scripts/appimage/", "scripts/windows/", "scripts/release/", "scripts/dev-channel/", "scripts/runtime/", "scripts/lib/", "assets/"];
  for (const folder of folders) {
    const files = tracked.filter((path) => path.startsWith(folder));
    assert.ok(files.length > 0, folder);
    assert.deepEqual(files.filter((path) => !affectsUpdating(path)), [], folder);
  }
  // A crate's build script sits beside its manifest; a source module may be called build.rs too.
  const manifests = tracked.filter((path) => /(^|\/)Cargo\.toml$/.test(path) || (/(^|\/)build\.rs$/.test(path) && tracked.includes(path.replace(/build\.rs$/, "Cargo.toml"))));
  assert.ok(manifests.length > 10);
  const files = [
    ...manifests,
    "Cargo.lock",
    "rust-toolchain.toml",
    "apps/desktop/src/main.rs",
    "apps/desktop/src/app.rs",
    "apps/desktop/src/app/start.rs",
    "apps/desktop/src/settings.rs",
    "apps/desktop/src/platform.rs",
    "apps/desktop/src/smoke.rs",
    "apps/desktop/src/shell/update.rs",
    "apps/desktop/src/shell/mod.rs",
    "apps/desktop/src/shell/core.rs",
    "apps/desktop/src/shell/host.rs",
    "apps/desktop/src/shell/settings.rs",
    "apps/desktop/src/shell/tray.rs",
    "apps/desktop/src/ui/update.rs",
    "apps/desktop/src/ui/mod.rs",
    "apps/desktop/src/ui/about.rs",
    "apps/desktop/src/ui/settings.rs",
    "modules/youtube/src/worker.rs",
    "sidecars/youtube-worker/src/main.ts",
    "sidecars/youtube-worker/src/worker-loop.ts",
    "sidecars/youtube-worker/src/worker-dispatch.ts",
    "scripts/notices.ts",
    ".github/workflows/build.yml",
    ".github/workflows/dev.yml",
    ".github/workflows/release.yml",
    ".github/workflows/runtime.yml",
    "package.json",
    "package-lock.json",
    "sidecars/package.json",
    "sidecars/bun.lock",
  ];
  for (const path of files) {
    assert.ok(tracked.includes(path), `${path} isn't in the repository`);
    assert.ok(affectsUpdating(path), path);
  }
});

test("a star stays in its folder, and new files run the tests", () => {
  for (const path of ["docs/a/b/c.md", "sidecars/youtube-worker/src/youtube-new.ts", "apps/desktop/src/app/scenes/a/b.rs", "docs/a\nb"]) assert.equal(affectsUpdating(path), false, path);
  for (const path of ["new.rs", "docs", "docsx/a.md", "README.md.orig", "crates/README.md", "crates/new/src/lib.rs", "sidecars/youtube-worker/src/youtube-a/b.ts", "sidecars/youtube-worker/src/youtubeXts", ".github/workflows/dev-runtime.yml"]) {
    assert.equal(affectsUpdating(path), true, path);
  }
});

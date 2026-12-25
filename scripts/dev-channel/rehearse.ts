/**
 * Rehearses publishing dev build N with this run's real files: publish.sh as it runs for real,
 * against a stand-in GitHub (scripts/release/stub-github.ts) seeded with earlier releases, a
 * local bare repository as the pointer's remote and a throwaway key. No token, no network, and
 * nothing is published.
 *
 * Usage: node scripts/dev-channel/rehearse.ts --files <dir> --number N --commit SHA \
 *          --change <text> --built-sums <file>
 * Prints a Markdown summary (also to $GITHUB_STEP_SUMMARY). Needs git, jq and minisign.
 */
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { appendFileSync, copyFileSync, linkSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { REPO, type Release, type World, assetPath, github, patch, stubBin } from "../release/stub-github.ts";
import { devTag, devVersion, parseDevVersion } from "./version.ts";

const { values } = parseArgs({ options: { files: { type: "string" }, number: { type: "string" }, commit: { type: "string" }, change: { type: "string" }, "built-sums": { type: "string" } } });
const { files, commit, change } = values;
const builtSums = values["built-sums"];
const number = Number(values.number);
if (files === undefined || commit === undefined || change === undefined || builtSums === undefined || parseDevVersion(devVersion(number, false)) === null) {
  console.error("rehearse: usage: rehearse.ts --files <dir> --number N --commit SHA --change <text> --built-sums <file>");
  process.exit(2);
}

const scripts = resolve(import.meta.dirname, "..");
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-rehearsal-"));
const bin = stubBin(join(scratch, "bin"));
const remote = join(scratch, "remote.git");
/** The files publish.sh adds. */
const ADDED = ["dev.json", "dev.json.minisig", "SHA256SUMS"];
const built = readdirSync(files, { withFileTypes: true })
  .filter((entry) => entry.isFile() && !ADDED.includes(entry.name))
  .map((entry) => entry.name)
  .toSorted();

// The stand-in `gh` first, and no token a real one could use.
const env: NodeJS.ProcessEnv = { ...process.env, PATH: `${bin}:${process.env["PATH"] ?? ""}`, GH_REPO: REPO, REMOTE: remote, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };
for (const name of ["GH_TOKEN", "GITHUB_TOKEN", "SIGNING_PASSWORD"]) delete env[name];

function run(command: string, args: readonly string[], extra: Readonly<Record<string, string>> = {}): string {
  const done = spawnSync(command, args, { encoding: "utf8", env: { ...env, ...extra } });
  assert.equal(done.status, 0, `${command} ${args.join(" ")} failed: ${done.error?.message ?? done.stdout + done.stderr}`);
  return done.stdout;
}

/** Streamed: the builds are hundreds of megabytes. */
const sha = (path: string) => run("sha256sum", ["--", path]).slice(0, 64);

interface Pair {
  /** The public key line. */
  readonly pub: string;
  /** The secret key file. */
  readonly key: string;
}

/** A throwaway key pair without a passphrase, Ed25519 as the app reads (minisign 2 needs `-E`). */
function keypair(name: string): Pair {
  const pub = join(scratch, `${name}.pub`);
  const key = join(scratch, `${name}.key`);
  const help = spawnSync("minisign", ["-h"], { encoding: "utf8" });
  run("minisign", ["-G", ...(`${help.stdout}${help.stderr}`.includes("-E") ? ["-E"] : []), "-W", "-p", pub, "-s", key]);
  return { pub: readFileSync(pub, "utf8").trim().split("\n").at(-1) ?? "", key };
}

/** The build's files linked into a folder of its own, which publish.sh then adds to. */
function stage(name: string, from: string): string {
  const to = join(scratch, name);
  mkdirSync(to);
  for (const file of built) {
    try {
      linkSync(join(from, file), join(to, file));
    } catch {
      // Another filesystem.
      copyFileSync(join(from, file), join(to, file));
    }
  }
  return to;
}

interface Published {
  readonly status: number | null;
  readonly output: string;
}

const MARKER = "<!-- ghost-tv-dev-channel -->";
const writes = (calls: readonly string[]) => calls.filter((call) => /-X (POST|PATCH|DELETE)/.test(call));
const pointer = () => run("git", ["--git-dir", remote, "show", "dev-channel:latest"]);
const pointerCommit = () => run("git", ["--git-dir", remote, "rev-parse", "dev-channel"]);

interface Build {
  /** The folder of its files. */
  readonly folder: string;
  readonly commit: string;
  readonly change: string;
  /** The file of their digests, from the build jobs. */
  readonly sums: string;
}

function rehearse(build: Build): string[] {
  const passed: string[] = [];
  const key = keypair("rehearsal");
  run("git", ["init", "-q", "--bare", remote]);

  // Earlier builds up to N-2 (N-1 stays free for the late run), enough that some are pruned.
  const earlier = Array.from({ length: 13 }, (_, i) => number - 14 + i).filter((n) => n >= 1);
  const byHand = number - 15 >= 1 ? [devTag(number - 15)] : [];
  const others: Release[] = [
    ...byHand.map((tag) => ({ tag, author: "someone", notes: "Made by hand." })),
    { tag: "tools-1796472000", assets: [{ name: "tools.json", body: "{}" }] },
    { tag: "v0.1.0", prerelease: false, assets: [{ name: "stable.json", body: "{}" }] },
  ];
  const seeded: Release[] = earlier.map((n) => ({ tag: devTag(n), notes: MARKER, commit: "1".repeat(40), assets: [{ name: "dev.json", body: "{}" }] }));
  const world: World = github(join(scratch, "github"), { remote, latest: "v0.1.0", link: true, releases: [...seeded, ...others] });
  env["GH_STUB"] = world.dir;
  const newest = earlier.at(-1);
  if (newest !== undefined) {
    run(join(scripts, "release", "pointer.sh"), [String(newest)], { BRANCH: "dev-channel", RELEASE: devTag(newest), MESSAGE: `dev-channel: build ${newest}` });
  }
  const find = (tag: string) => world.state().releases.find((r) => r.tag_name === tag);
  const untouched = () => JSON.stringify(others.map((r) => find(r.tag)));
  const before = untouched();

  const publish = (dir: string, n: number, pub: string): Published => {
    const done = spawnSync(join(scripts, "dev-channel", "publish.sh"), [dir], {
      encoding: "utf8",
      env: { ...env, NUMBER: String(n), COMMIT: build.commit, CHANGE: build.change, BUILT_SUMS: resolve(build.sums), PUBKEY: pub, SIGNING_KEY_FILE: key.key },
    });
    const output = done.stdout + done.stderr + (done.error?.message ?? "");
    // Behind a mark, so an expected refusal's `::error::` isn't taken for this step's.
    console.error(output.trimEnd().replace(/^/gm, "  | "));
    return { status: done.status, output };
  };

  const dir = stage("build", build.folder);
  const first = publish(dir, number, key.pub);
  assert.equal(first.status, 0, "publishing failed");
  const tag = devTag(number);
  const release = find(tag);
  assert.ok(release !== undefined, `there is no release ${tag}`);
  assert.deepEqual([release.draft, release.prerelease, release.make_latest], [false, true, "false"], "published, a prerelease, never latest");
  assert.equal(world.state().latest, "v0.1.0", "the stable release stays latest");
  assert.ok(release.body?.includes(MARKER), "the notes carry the line prune.sh knows its releases by");
  assert.deepEqual(release.assets.map((a) => a.name).toSorted(), [...built, ...ADDED].toSorted(), "exactly the build's files, the feed, its signature and the sums");
  const sums = new Map(
    readFileSync(build.sums, "utf8")
      .split(/\r?\n/)
      .map((line) => [line.slice(66), line.slice(0, 64)] as const),
  );
  for (const asset of release.assets) {
    const digest = sha(assetPath(world, release, asset.name));
    assert.equal(digest, sha(join(dir, asset.name)), `${asset.name} in the release isn't the file uploaded`);
    if (!ADDED.includes(asset.name)) assert.equal(digest, sums.get(asset.name), `${asset.name} isn't the file its build made`);
  }
  passed.push(`\`${tag}\` is a published pre-release, not latest, with ${release.assets.length} files, their digests as built`);

  assert.equal(pointer(), `${number}\n`, "the pointer names the build");
  passed.push(`the pointer names ${number}`);

  const feedPath = assetPath(world, release, "dev.json");
  run("minisign", ["-V", "-H", "-q", "-P", key.pub, "-m", feedPath, "-x", assetPath(world, release, "dev.json.minisig")]);
  interface File {
    readonly url: string;
    readonly sha256: string;
  }
  const feed: { readonly channel: string; readonly version: string; readonly targets: { readonly [target: string]: File & { readonly download?: File } } } = JSON.parse(readFileSync(feedPath, "utf8"));
  assert.deepEqual([feed.channel, feed.version], ["dev", devVersion(number, false)]);
  const named = Object.values(feed.targets).flatMap((t): File[] => (t.download === undefined ? [t] : [t, t.download]));
  assert.equal(named.length, 3, "the AppImage, the Windows zip and the setup");
  for (const file of named) {
    const name = decodeURIComponent(file.url.slice(file.url.lastIndexOf("/") + 1));
    assert.ok(release.assets.some((a) => a.name === name), `the feed names ${name}, which isn't in the release`);
    assert.equal(sha(assetPath(world, release, name)), file.sha256, `the feed's digest of ${name}`);
  }
  passed.push("the feed verifies with the key (prehashed) and names files in the release, with their digests");

  const published = [...earlier, number];
  const kept = published.slice(-10).map(devTag);
  const left = world.state().releases.filter((r) => r.tag_name.startsWith("dev-") && !byHand.includes(r.tag_name)).map((r) => r.tag_name);
  assert.deepEqual(left.toSorted(), kept.toSorted(), "the ten newest dev builds are left");
  assert.equal(untouched(), before, "nothing else was touched");
  passed.push(`${published.length - kept.length} old dev builds pruned; the stable, tools and hand-made releases untouched`);

  const state = JSON.stringify(world.state());
  const head = pointerCommit();
  let calls = world.calls().length;
  const again = publish(dir, number, key.pub);
  assert.equal(again.status, 0, "running it again failed");
  assert.deepEqual(writes(world.calls().slice(calls)), [], "a second run writes nothing");
  assert.equal(JSON.stringify(world.state()), state);
  assert.equal(pointerCommit(), head);
  passed.push("running it again changes nothing");

  if (number > 1) {
    calls = world.calls().length;
    const late = publish(stage("late", build.folder), number - 1, key.pub);
    assert.equal(late.status, 0, "a late older build fails");
    assert.match(late.output, /superseded/);
    assert.deepEqual(writes(world.calls().slice(calls)), [], "a late older build publishes nothing");
    assert.equal(pointerCommit(), head, "the pointer stays");
    passed.push(`dev-${number - 1} finishing late publishes nothing and the pointer stays`);
  }

  calls = world.calls().length;
  const wrong = publish(stage("wrong-key", build.folder), number + 1, keypair("another").pub);
  assert.notEqual(wrong.status, 0, "a feed signed with another key was published");
  assert.match(wrong.output, /doesn't verify/);
  assert.deepEqual(writes(world.calls().slice(calls)), [], "nothing is created before the signature verifies");
  assert.equal(pointerCommit(), head);
  passed.push("with another public key it stops before creating anything");

  patch(world, { workflows: "2".repeat(40) });
  calls = world.calls().length;
  const overtaken = publish(stage("overtaken", build.folder), number + 1, key.pub);
  assert.equal(overtaken.status, 0, "a build overtaken by a change of the workflows fails");
  assert.match(overtaken.output, /a later merge changed the workflows/);
  assert.deepEqual(writes(world.calls().slice(calls)), [], "an overtaken build creates nothing");
  assert.equal(pointerCommit(), head, "the pointer stays");
  passed.push(`dev-${number + 1}, overtaken by a merge that changed the workflows, publishes nothing and succeeds`);
  return passed;
}

let lines: string[];
try {
  lines = rehearse({ folder: files, commit, change, sums: builtSums }).map((check) => `- ${check}`);
} catch (error) {
  process.exitCode = 1;
  console.error(String(error));
  lines = ["**Failed**: see the step's log. Publishing this build for real would likely fail the same way."];
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
const summary = `### Dev channel rehearsal: ${devTag(number)}\n\nA stand-in GitHub, a local repository and a throwaway key; nothing was published.\n\n${lines.join("\n")}\n`;
process.stdout.write(summary);
const step = process.env["GITHUB_STEP_SUMMARY"];
if (step) appendFileSync(step, summary);

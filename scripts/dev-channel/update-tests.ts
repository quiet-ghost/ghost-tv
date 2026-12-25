/**
 * Whether the end-to-end update tests run for a build of a commit: prints `run=true|false` and
 * `why=…` (also appended to $GITHUB_OUTPUT when set). False only when nothing that can affect
 * updating changed since the build it's compared with; anything that can't be told is true.
 * A commit message with the line `Update-tests: full` asks for them.
 *
 * Usage, in a clone with the whole history:
 *   GH_REPO=<owner/name> node scripts/dev-channel/update-tests.ts --commit SHA --channel [--force]
 *     compares with the last published dev build
 *   node scripts/dev-channel/update-tests.ts --commit SHA --test [--master <ref>] [--force]
 *     compares with where the commit left master (default origin/master)
 */
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { ghApi } from "./gh.ts";
import { readDevPointer } from "./pointer.ts";
import { devTag } from "./version.ts";

/**
 * Paths that can't affect updating, as GitHub's path filters read them; dev.yml's `paths-ignore`
 * is this list. A path belongs here only if changing it couldn't alter finding, downloading,
 * checking, swapping, confirming or undoing an update, or the files an update must keep (settings,
 * queue, history). Whether a new version opens at all isn't left to these tests: every dev build's
 * window is opened on both systems, and an update that doesn't start is undone. Everything else
 * runs the tests, new files included.
 */
export const CANNOT_AFFECT_UPDATING: readonly string[] = [
  "docs/**",
  "README.md",
  "AGENTS.md",
  ".oxlintrc.json",
  "clippy.toml",
  "licenses/**",
  "tools/**",
  ".github/assets/**",
  ".github/release-notes/**",
  ".github/workflows/ci.yml",
  ".github/workflows/notices.yml",
  ".github/workflows/pr-title.yml",
  ".github/workflows/release-please.yml",
  ".github/workflows/site.yml",
  ".github/workflows/tools.yml",
  "apps/site/**",
  "scripts/tools/**",
  "scripts/arch-check-exceptions.txt",
  "scripts/arch-check.ts",
  "scripts/dev",
  "scripts/fetch-libmpv-windows.ts",
  "scripts/file-size-exceptions.txt",
  "scripts/file-size.ts",
  "scripts/guardrails.sh",
  "scripts/guardrails.ts",
  "scripts/icons",
  "scripts/icons.ts",
  "scripts/screenshot-images",
  "scripts/screenshot-images.ts",
  "scripts/screenshots",
  "scripts/screenshots.ts",
  "scripts/snap-diff",
  "scripts/snap-diff.ts",
  "scripts/unsafe-allowlist.txt",
  "apps/desktop/src/app/scenes.rs",
  "apps/desktop/src/app/scenes/**",
  "apps/desktop/src/app/live.rs",
  "apps/desktop/src/app/twitch.rs",
  "apps/desktop/src/connect.rs",
  "apps/desktop/src/feed.rs",
  "apps/desktop/src/suggest.rs",
  "apps/desktop/src/modules/**",
  "apps/desktop/src/shell/chat.rs",
  "apps/desktop/src/shell/palette.rs",
  "apps/desktop/src/ui/account.rs",
  "apps/desktop/src/ui/avatar.rs",
  "apps/desktop/src/ui/connect.rs",
  "apps/desktop/src/ui/grid.rs",
  "apps/desktop/src/ui/mini.rs",
  "apps/desktop/src/ui/modes.rs",
  "apps/desktop/src/ui/notices.rs",
  "apps/desktop/src/ui/palette.rs",
  "apps/desktop/src/ui/suggest.rs",
  "apps/desktop/src/ui/watch.rs",
  "crates/browser-signin/src/**",
  "crates/ghost-images/src/**",
  "crates/ghost-player/examples/**",
  "crates/ghost-player/src/**",
  "crates/ghost-ui/assets/**",
  "crates/ghost-ui/src/**",
  "crates/media-ui/src/**",
  "crates/mpv-surface/examples/**",
  "crates/mpv-surface/src/**",
  "crates/stream-contract/src/**",
  "crates/twitch-core/src/**",
  "modules/stream-legacy/src/**",
  "modules/twitch/src/**",
  "modules/youtube/src/js_runtime.rs",
  "modules/youtube/src/lib.rs",
  "modules/youtube/src/page.rs",
  "modules/youtube/src/protocol.rs",
  "modules/youtube/src/resolve.rs",
  "modules/youtube/src/state.rs",
  "modules/youtube/src/ui/**",
  "sidecars/host-service/**",
  "sidecars/overlay/**",
  "sidecars/packages/**",
  "sidecars/scripts/**",
  "sidecars/youtube-worker/src/browser-*.ts",
  "sidecars/youtube-worker/src/chromium-*.ts",
  "sidecars/youtube-worker/src/feed-*.ts",
  "sidecars/youtube-worker/src/youtube-*.ts",
];

const literal = (text: string) => text.replace(/[.+?^${}()|[\]\\]/g, "\\$&");

/** `*` stays within one folder, `**` doesn't; the rest is literal. */
function expression(pattern: string): RegExp {
  const source = pattern
    .split("**")
    .map((part) => part.split("*").map(literal).join("[^/]*"))
    .join(".*");
  return new RegExp(`^${source}$`, "s");
}

const HARMLESS = CANNOT_AFFECT_UPDATING.map(expression);

/** Whether a change to `path` calls for the end-to-end update tests: true unless it's on the list. */
export function affectsUpdating(path: string): boolean {
  return !HARMLESS.some((pattern) => pattern.test(path));
}

interface Decision {
  readonly run: boolean;
  readonly why: string;
}

/** The commit to compare with, and what to call it. */
type Base = { readonly ok: true; readonly commit: string; readonly name: string } | { readonly ok: false; readonly why: string };

type Git = { readonly ok: true; readonly out: string } | { readonly ok: false; readonly status: number | null; readonly error: string };

function git(...args: readonly string[]): Git {
  const run = spawnSync("git", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 120_000 });
  if (run.status === 0) return { ok: true, out: run.stdout };
  return { ok: false, status: run.status, error: (run.error?.message ?? run.stderr).trim() || `git ${args[0] ?? ""} failed` };
}

const short = (commit: string) => commit.slice(0, 7);
const no = (why: string): Base => ({ ok: false, why });

/** The last published dev build's commit, checked against what this clone says about it. */
function published(commit: string): Base {
  const repo = process.env["GH_REPO"];
  if (!repo) return no("GH_REPO=<owner/name> isn't set, so the last published build can't be found");
  const pointer = readDevPointer(repo);
  if (!pointer.ok) {
    // The advice to run the job again is for state.ts, which stops there; this goes on.
    const error = pointer.error.replace(", so nothing is decided", "").replace(/\.? Run this job again\.$/, "");
    return no(`the last published dev build can't be read: ${error}`);
  }
  if (pointer.number === 0) return no("this is the first dev build, so there's nothing to compare with");
  const tag = devTag(pointer.number);
  // Finds published releases only, never drafts.
  const release = ghApi(`repos/${repo}/releases/tags/${tag}`);
  if (!release.ok) {
    return no(release.missing ? `${tag}, which the dev channel points at, isn't a published release` : `the release ${tag} can't be read: ${release.error}`);
  }
  const tagged = ghApi(`repos/${repo}/commits/tags/${tag}`);
  if (!tagged.ok) return no(`the commit of the tag ${tag} can't be read: ${tagged.error}`);
  const found: { readonly sha?: string } = JSON.parse(tagged.body);
  const base = String(found.sha);
  if (!/^[0-9a-f]{40}$/.test(base)) return no(`GitHub gave no commit for the tag ${tag}`);
  if (!git("cat-file", "-e", `${base}^{commit}`).ok) return no(`${tag}'s commit ${short(base)} isn't in this clone`);
  const ancestor = git("merge-base", "--is-ancestor", base, commit);
  if (!ancestor.ok) {
    return no(ancestor.status === 1 ? `${tag}'s commit ${short(base)} isn't an ancestor of ${short(commit)}` : `git couldn't compare ${tag} with ${short(commit)}: ${ancestor.error}`);
  }
  // A build's number is its place on master's line, so another count means the tag isn't that build.
  const count = git("rev-list", "--count", "--first-parent", base);
  if (!count.ok) return no(`git couldn't count ${tag}'s commit: ${count.error}`);
  if (Number(count.out) !== pointer.number) return no(`${tag} is on a commit with number ${count.out.trim()}, not ${pointer.number}`);
  return { ok: true, commit: base, name: tag };
}

/** Where `commit` left master. */
function branchedFrom(commit: string, master: string): Base {
  const found = git("merge-base", master, commit);
  if (!found.ok) return no(`there's no merge base with ${master}: ${found.error}`);
  const base = found.out.trim();
  if (base === commit) return no(`${short(commit)} is on ${master} already, so there's nothing to compare`);
  return { ok: true, commit: base, name: `${short(base)} on ${master}` };
}

/** A line of its own, so a message that only talks about it doesn't count. */
const ASKS = /^update-tests:[ \t]*full$/i;
const NAMED = 3;
const PATH_MAX = 100;
const WHY_MAX = 400;

function compare(base: { readonly commit: string; readonly name: string }, commit: string): Decision {
  const shallow = git("rev-parse", "--is-shallow-repository");
  if (!shallow.ok || shallow.out.trim() !== "false") return { run: true, why: "this clone is shallow, so what changed can't be told" };
  const messages = git("log", "--format=%B", `${base.commit}..${commit}`);
  if (!messages.ok) return { run: true, why: `the commit messages since ${base.name} can't be read: ${messages.error}` };
  if (messages.out.split("\n").some((line) => ASKS.test(line.trim()))) return { run: true, why: `a commit since ${base.name} says Update-tests: full` };
  // Without renames a moved file counts where it was, too.
  const diff = git("diff", "--name-only", "--no-renames", "--no-relative", "-z", base.commit, commit);
  if (!diff.ok) return { run: true, why: `what changed since ${base.name} can't be read: ${diff.error}` };
  const changed = diff.out.split("\0").filter((path) => path !== "");
  const affecting = changed.filter(affectsUpdating);
  if (affecting.length === 0) {
    return { run: false, why: `nothing since ${base.name} can affect updating (${changed.length} ${changed.length === 1 ? "file" : "files"} changed)` };
  }
  const names = affecting.slice(0, NAMED).map((path) => (path.length > PATH_MAX ? `…${path.slice(-PATH_MAX)}` : path));
  const more = affecting.length - names.length;
  return { run: true, why: `changed since ${base.name}: ${names.join(", ")}${more > 0 ? ` and ${more} more` : ""}` };
}

/** Paths and errors are anyone's text: one line, no control characters, not endless. */
function oneLine(text: string): string {
  const line = text.replace(/[\s\p{Cc}\p{Cf}\p{Cs}]+/gu, " ").trim();
  const characters = [...line];
  return characters.length <= WHY_MAX ? line : `${characters.slice(0, WHY_MAX - 1).join("")}…`;
}

const USAGE = "update-tests.ts --commit <sha> (--channel | --test [--master <ref>]) [--force]";

function fail(message: string): never {
  console.error(`::error::update-tests: ${oneLine(message)}. Usage: ${USAGE}`);
  process.exit(1);
}

function options() {
  try {
    return parseArgs({ options: { commit: { type: "string" }, channel: { type: "boolean" }, test: { type: "boolean" }, master: { type: "string" }, force: { type: "boolean" } } }).values;
  } catch (error) {
    return fail(String(error));
  }
}

function main(): void {
  const values = options();
  const commit = values.commit ?? "";
  if (!/^[0-9a-f]{40}$/.test(commit)) fail(`--commit ${commit || "(missing)"} isn't a full commit hash`);
  if (values.channel === values.test) fail("say which build this is: --channel or --test");
  if (values.channel === true && values.master !== undefined) fail("--master goes with --test only");

  let decision: Decision;
  try {
    if (values.force === true) {
      decision = { run: true, why: "they were asked for (--force)" };
    } else {
      const base = values.channel === true ? published(commit) : branchedFrom(commit, values.master ?? "origin/master");
      decision = base.ok ? compare(base, commit) : { run: true, why: base.why };
    }
  } catch (error) {
    decision = { run: true, why: `what changed can't be told: ${String(error)}` };
  }
  const lines = `run=${decision.run}\nwhy=${oneLine(decision.why)}\n`;
  process.stdout.write(lines);
  const output = process.env["GITHUB_OUTPUT"];
  if (output) appendFileSync(output, lines);
}

if (import.meta.main) main();

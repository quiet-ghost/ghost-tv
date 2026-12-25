/**
 * Waits for CI (ci.yml's push run on master) of a commit, and exits 0 only when it succeeded: a
 * dev build is published from a commit that passed. The newest run decides. A failed read is tried
 * again, and never counts as a pass.
 *
 * Usage: COMMIT=<sha> GH_REPO=<owner/name> node scripts/dev-channel/ci-passed.ts
 * Tests shorten the waits with CI_PASSED_POLL_MS, CI_PASSED_APPEAR_MS and CI_PASSED_LIMIT_MS.
 */
import { ghApi } from "./gh.ts";

interface Run {
  readonly head_sha: string;
  readonly head_branch: string;
  readonly event: string;
  readonly status: string;
  readonly conclusion: string | null;
  readonly html_url: string;
  readonly created_at: string;
  readonly run_number: number;
}

function fail(message: string): never {
  console.error(`::error::ci-passed: ${message}`);
  process.exit(1);
}

const commit = process.env["COMMIT"] ?? "";
const repo = process.env["GH_REPO"] || fail("GH_REPO=<owner/name> isn't set");
if (!/^[0-9a-f]{40}$/.test(commit)) fail(`COMMIT "${commit}" isn't a full commit hash`);

const interval = (name: string, fallback: number): number => Number(process.env[name] || fallback);
const poll = interval("CI_PASSED_POLL_MS", 20_000);
const appear = interval("CI_PASSED_APPEAR_MS", 10 * 60_000);
const limit = interval("CI_PASSED_LIMIT_MS", 45 * 60_000);
const minutes = (ms: number) => Math.round(ms / 60_000);
/** Failed reads in a row before the wait is given up: GitHub's short outages shouldn't end it. */
const PATIENCE = 10;

type Read = { readonly ok: true; readonly run: Run | undefined } | { readonly ok: false; readonly error: string };

function newest(): Read {
  const answer = ghApi(`repos/${repo}/actions/workflows/ci.yml/runs?head_sha=${commit}&event=push&branch=master&per_page=100`);
  if (!answer.ok) return answer;
  const page: { readonly workflow_runs: readonly Run[] } = JSON.parse(answer.body);
  const run = page.workflow_runs
    .filter((found) => found.head_sha === commit && found.event === "push" && found.head_branch === "master")
    .toSorted((a, b) => a.created_at.localeCompare(b.created_at) || a.run_number - b.run_number)
    .at(-1);
  return { ok: true, run };
}

const pause = () => new Promise((done) => setTimeout(done, poll));

const started = Date.now();
let said = "";
let errors = 0;
for (;;) {
  const read = newest();
  const waited = Date.now() - started;
  if (!read.ok) {
    errors += 1;
    if (errors >= PATIENCE || waited >= limit) fail(`couldn't read CI's runs (${errors} in a row), which isn't a pass: ${read.error}. Nothing was published; run this job again.`);
    if (errors === 1) console.log(`ci-passed: couldn't read CI's runs, trying again: ${read.error}`);
    await pause();
    continue;
  }
  errors = 0;
  const { run } = read;
  if (run === undefined) {
    if (waited >= appear) fail(`no CI run of ${commit} on master appeared within ${minutes(appear)} minutes. Check Actions › CI, run it for this commit, then re-run this job. Nothing was published.`);
  } else if (run.status === "completed") {
    if (run.conclusion === "success") {
      console.log(`ci-passed: CI passed for ${commit}: ${run.html_url}`);
      process.exit(0);
    }
    fail(`CI's run of ${commit} ended ${run.conclusion ?? "without a conclusion"}: ${run.html_url}. Nothing was published. To publish this commit, fix or re-run that CI run until it passes, then re-run this job.`);
  } else if (waited >= limit) {
    fail(`CI's run of ${commit} is still ${run.status} after ${minutes(limit)} minutes: ${run.html_url}. Nothing was published; re-run this job once it has passed.`);
  }
  const state = run === undefined ? "no run yet" : `${run.status}: ${run.html_url}`;
  if (state !== said) console.log(`ci-passed: waiting for CI of ${commit} (${state})`);
  said = state;
  await pause();
}

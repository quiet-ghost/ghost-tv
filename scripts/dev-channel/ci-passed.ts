/**
 * Waits for CI (ci.yml's push run on master) of a commit, and exits 0 only when it succeeded: a
 * dev build is published from a commit that passed. The newest run decides.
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

function newest(): Run | undefined {
  const answer = ghApi(`repos/${repo}/actions/workflows/ci.yml/runs?head_sha=${commit}&event=push&branch=master&per_page=100`);
  if (!answer.ok) fail(`couldn't read CI's runs, which isn't a pass: ${answer.error}. Run this job again.`);
  const page: { readonly workflow_runs: readonly Run[] } = JSON.parse(answer.body);
  return page.workflow_runs
    .filter((run) => run.head_sha === commit && run.event === "push" && run.head_branch === "master")
    .toSorted((a, b) => a.created_at.localeCompare(b.created_at) || a.run_number - b.run_number)
    .at(-1);
}

const started = Date.now();
let said = "";
for (;;) {
  const run = newest();
  const waited = Date.now() - started;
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
  await new Promise((done) => setTimeout(done, poll));
}

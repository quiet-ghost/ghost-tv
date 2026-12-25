/**
 * Whether build N of a commit still needs to be made, from a read-only look at GitHub: prints
 * `build=true|false` and `why=…` (also appended to $GITHUB_OUTPUT when set). False when N is
 * published from this commit and pointed at, or the channel is past it. Fails when dev-N was
 * published from another commit, or is published but the channel doesn't point at it: a new build
 * would differ from the published one, so only the publish job that made it can finish.
 *
 * Usage: GH_REPO=<owner/name> node scripts/dev-channel/state.ts --number N --commit SHA
 */
import { appendFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { ghApi } from "./gh.ts";
import { DEV_NUMBER_MAX, devTag } from "./version.ts";

function fail(message: string): never {
  console.error(`::error::state: ${message}`);
  process.exit(1);
}

const { values } = parseArgs({ options: { number: { type: "string" }, commit: { type: "string" } } });
const number = Number(values.number);
const commit = values.commit ?? "";
if (!/^[1-9][0-9]*$/.test(values.number ?? "") || number > DEV_NUMBER_MAX) fail(`--number ${values.number ?? "(missing)"} isn't a build number`);
if (!/^[0-9a-f]{40}$/.test(commit)) fail(`--commit ${commit || "(missing)"} isn't a full commit hash`);
const repo = process.env["GH_REPO"] || fail("GH_REPO=<owner/name> isn't set");
const tag = devTag(number);

/** The body of one call, or null for GitHub's 404; anything else stops here. */
function read(endpoint: string, what: string): string | null {
  const answer = ghApi(`repos/${repo}/${endpoint}`);
  if (answer.ok) return answer.body;
  if (answer.missing) return null;
  return fail(`couldn't read ${what}, so nothing is decided: ${answer.error}. Run this job again.`);
}

/** The build the dev channel points at; 0 before the first. */
function pointed(): number {
  const body = read("contents/latest?ref=dev-channel", "the dev channel's pointer");
  if (body === null) return 0;
  const file: { readonly content?: string } = JSON.parse(body);
  const text = Buffer.from(file.content ?? "", "base64").toString("latin1");
  // The app's rule: digits and at most one final newline.
  const digits = /^([1-9][0-9]{0,11})\n?$/.exec(text)?.[1];
  if (digits === undefined || text.length > 32 || Number(digits) > DEV_NUMBER_MAX) {
    fail(`the dev-channel branch's "latest" isn't a build number (${JSON.stringify(text.slice(0, 40))}), so no app follows it. Put the newest published build's number in it.`);
  }
  return Number(digits);
}

/** Whether dev-N is published (drafts have no tag, so they aren't found). */
const published = read(`releases/tags/${tag}`, `the release ${tag}`) !== null;
if (published) {
  const body = read(`commits/tags/${tag}`, `the commit of the tag ${tag}`) ?? fail(`the release ${tag} has no tag`);
  const tagged: { readonly sha: string } = JSON.parse(body);
  if (tagged.sha !== commit) fail(`${tag} was published from ${tagged.sha}, not from ${commit}: one number means one commit (was master's history rewritten?). Nothing is built.`);
}

const latest = pointed();
function decide(build: boolean, why: string): void {
  const lines = `build=${build}\nwhy=${why}\n`;
  process.stdout.write(lines);
  const output = process.env["GITHUB_OUTPUT"];
  if (output) appendFileSync(output, lines);
}

if (latest > number) decide(false, `superseded: the dev channel is at dev-${latest}, past ${tag}`);
else if (published && latest === number) decide(false, `${tag} is already published from this commit and the dev channel points at it`);
else if (published) {
  fail(`${tag} is published but the dev channel doesn't point at it (it is at ${latest === 0 ? "nothing yet" : `dev-${latest}`}). Re-run the failed publish job of the run that made ${tag} ("Re-run failed jobs"), which finishes it; if that run is gone, delete the release ${tag} and its tag and run this again.`);
} else decide(true, `${tag} isn't published yet`);

/**
 * A dev build's number, version and line on what changed, read from git.
 *
 * Usage, in the repository's root:
 *   node scripts/dev-channel/version.ts --channel               HEAD, a commit of master, as published
 *   CHANGE="<text>" node scripts/dev-channel/version.ts --test  anything else: never published
 *
 * Prints `key=value` lines (number, version, tag, test, commit, change) and appends them to
 * $GITHUB_OUTPUT when set. `--master <ref>` says where master is (default origin/master). Needs
 * the whole history.
 */
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { parseArgs } from "node:util";

/** The pointer's bound, as the app reads it. */
export const DEV_NUMBER_MAX = 100_000_000_000;

export interface DevVersion {
  readonly number: number;
  /** A build that's never published. */
  readonly test: boolean;
}

const DEV_VERSION = /^0\.0\.0-dev-([1-9][0-9]*)(-test)?$/;

/** A dev build's version taken apart, or null when `text` isn't exactly one. */
export function parseDevVersion(text: string): DevVersion | null {
  const found = DEV_VERSION.exec(text);
  const number = Number(found?.[1]);
  if (found === null || number > DEV_NUMBER_MAX) return null;
  return { number, test: found[2] !== undefined };
}

export const devVersion = (number: number, test: boolean): string => `0.0.0-dev-${number}${test ? "-test" : ""}`;

/** The release a channel build is published as. */
export const devTag = (number: number): string => `dev-${number}`;

const CHANGE_MAX = 100;

/** One harmless line of at most 100 characters; a title is anyone's text. */
export function cleanChange(text: string): string {
  const line = text
    .replace(/[\s\u0085\p{Zl}\p{Zp}]+/gu, " ")
    // Control, format (bidi overrides, zero width) and unpaired surrogate characters.
    .replace(/[\p{Cc}\p{Cf}\p{Cs}]/gu, "")
    .replace(/ {2,}/g, " ")
    .trim();
  const characters = [...line];
  if (characters.length <= CHANGE_MAX) return line;
  return `${characters.slice(0, CHANGE_MAX - 1).join("").trimEnd()}…`;
}

function fail(message: string): never {
  console.error(`::error::version: ${message}`);
  process.exit(1);
}

function git(...args: readonly string[]): string {
  try {
    return execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 16 * 1024 * 1024 }).trim();
  } catch (error) {
    return fail(`git ${args.join(" ")} failed, so there is no version and nothing is built from it (${String(error)}). Run this in a clone with the whole history and master fetched.`);
  }
}

const count = (...revisions: readonly string[]) => Number(git("rev-list", "--count", "--first-parent", ...revisions));

function main(): void {
  const { values } = parseArgs({ options: { channel: { type: "boolean" }, test: { type: "boolean" }, master: { type: "string" } } });
  if (values.channel === values.test) fail("say which build this is: --channel (a commit of master) or --test");
  const test = values.test === true;
  const master = values.master ?? "origin/master";
  // A shallow history counts short, which would give a build an older number.
  if (git("rev-parse", "--is-shallow-repository") !== "false") {
    fail("this clone is shallow, so its commits can't be counted. Fetch the whole history (actions/checkout with fetch-depth: 0, or git fetch --unshallow).");
  }
  const commit = git("rev-parse", "--verify", "HEAD^{commit}");
  let number: number;
  if (test) {
    // The number the next merge gets, however far this branch is ahead of or behind master.
    number = count(master) - count(master, `^${commit}`) + 1;
  } else {
    number = count(commit);
    const behind = count(master) - number;
    if (behind < 0 || git("rev-parse", "--verify", `${master}~${behind}`) !== commit) {
      fail(`${commit} isn't a commit of ${master} (on its first-parent line), so it has no channel number. Only merged commits are published; build a test version with --test.`);
    }
  }
  if (number < 1 || number > DEV_NUMBER_MAX) fail(`${number} isn't a build number (1 to ${DEV_NUMBER_MAX})`);
  const title = (test ? process.env["CHANGE"] : undefined) || git("log", "-1", "--format=%s", commit);
  const lines = [
    `number=${number}`,
    `version=${devVersion(number, test)}`,
    `tag=${devTag(number)}`,
    `test=${test}`,
    `commit=${commit}`,
    `change=${cleanChange(title) || commit.slice(0, 7)}`,
  ]
    .map((line) => `${line}\n`)
    .join("");
  process.stdout.write(lines);
  const output = process.env["GITHUB_OUTPUT"];
  if (output) appendFileSync(output, lines);
}

if (import.meta.main) main();

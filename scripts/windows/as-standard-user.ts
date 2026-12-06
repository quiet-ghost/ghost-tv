/**
 * Runs a command as this Windows account with a standard user's rights (`runas /trustlevel:0x20000`,
 * "Basic User": the Administrators group is deny-only, though the integrity label stays as it was),
 * waits for it,
 * prints its output and exits with its exit code. On a CI runner, whose account is an administrator,
 * that makes any write outside the account's own folders and keys fail, where it would otherwise
 * succeed unseen.
 *
 * Usage: node scripts/windows/as-standard-user.ts -- <program> [args...]
 *   The command gets PATH and the variables named in KEEP from here; runas starts it with the
 *   account's own environment otherwise.
 */
import { appendFileSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fail, run } from "./run.ts";

// Not GITHUB_STEP_SUMMARY: a standard user may not write the runner's file. The command's summary
// lines go to GHOST_TV_SUMMARY, copied there afterwards.
const KEEP = ["PATH", "CI", "GITHUB_ACTIONS", "NODE_OPTIONS"];

if (process.platform !== "win32") fail("standard user", "this runs on Windows");
const at = process.argv.indexOf("--");
const command = at === -1 ? [] : process.argv.slice(at + 1);
if (command.length === 0) fail("standard user", "usage: node scripts/windows/as-standard-user.ts -- <program> [args...]");

/** `text` quoted for cmd: in double quotes; a `"` or `%` in it would be read as cmd syntax. */
function quoted(text: string): string {
  if (/["%\r\n]/.test(text)) fail("standard user", `can't pass ${JSON.stringify(text)} through cmd`);
  return `"${text}"`;
}

const dir = mkdtempSync(join(tmpdir(), "ghost-tv-standard-user-"));
const log = join(dir, "output.log");
const code = join(dir, "exit-code.txt");
const script = join(dir, "run.cmd");
const summaryLines = join(dir, "summary.md");
const env = [
  ...KEEP.filter((name) => process.env[name] !== undefined).map((name) => `set "${name}=${(process.env[name] ?? "").replaceAll('"', "")}"`),
  `set "GHOST_TV_SUMMARY=${summaryLines}"`,
];
writeFileSync(
  script,
  [
    "@echo off",
    ...env,
    `cd /d ${quoted(process.cwd())}`,
    `${command.map(quoted).join(" ")} > ${quoted(log)} 2>&1`,
    `echo %ERRORLEVEL% > ${quoted(code)}`,
    "",
  ].join("\r\n"),
);
console.log(run("runas.exe", ["/showtrustlevels"]).stdout);
const started = run("runas.exe", ["/trustlevel:0x20000", `cmd.exe /d /c ${script}`]);
console.log(`runas -> exit ${started.status}: ${started.stdout} ${started.stderr}`);
if (started.status !== 0) fail("standard user", "runas couldn't start the command with a standard user's rights");
const deadline = Date.now() + 60 * 60 * 1000;
while (!existsSync(code)) {
  if (Date.now() > deadline) fail("standard user", "the command didn't finish within an hour");
  await new Promise((done) => setTimeout(done, 2000));
}
// The exit code is written once the output is complete.
await new Promise((done) => setTimeout(done, 500));
console.log(existsSync(log) ? readFileSync(log, "utf8") : "(no output)");
const jobSummary = process.env["GITHUB_STEP_SUMMARY"];
if (jobSummary !== undefined && jobSummary !== "" && existsSync(summaryLines)) appendFileSync(jobSummary, readFileSync(summaryLines, "utf8"));
const status = Number.parseInt(readFileSync(code, "utf8").trim(), 10);
process.exit(Number.isNaN(status) ? 1 : status);

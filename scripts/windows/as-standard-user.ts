/**
 * Runs a command as this Windows account with a standard user's rights (`runas /trustlevel:0x20000`,
 * "Basic User": the Administrators group is deny-only; the integrity label stays as it was), waits
 * for it, streams its output as it runs and exits with its exit code. On a CI runner, whose account
 * is an administrator, that makes writes to places only an administrator may write (HKLM\Software,
 * Program Files) fail, for the command and everything it starts, where they would otherwise succeed
 * unseen.
 *
 * Usage: node scripts/windows/as-standard-user.ts [--minutes <n>] -- <program> [args...]
 *   The command gets PATH and the variables named in KEEP from here; runas starts it with the
 *   account's own environment otherwise. It gets --minutes (default 30): keep the job's
 *   timeout-minutes above the sum of its commands' minutes, so a hang is reported here, with its
 *   output.
 */
import { appendFileSync, closeSync, existsSync, mkdtempSync, openSync, readFileSync, readSync, statSync, writeFileSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fail, run, runCheck } from "./run.ts";

// Not GITHUB_STEP_SUMMARY: a standard user may not write the runner's file. The command's summary
// lines go to GHOST_TV_SUMMARY, copied there afterwards.
const KEEP = ["PATH", "CI", "GITHUB_ACTIONS", "NODE_OPTIONS"];
/** Unless --minutes says otherwise. */
const DEFAULT_MINUTES = 30;

/** `text` quoted for cmd: in double quotes; a `"` or `%` in it would be read as cmd syntax. */
function quoted(text: string): string {
  if (/["%\r\n]/.test(text)) fail("standard user", `can't pass ${JSON.stringify(text)} through cmd`);
  return `"${text}"`;
}

/** A `set "NAME=value"` line; a value with `%`, `"` or a line break can't pass through cmd as given. */
function setLine(name: string, value: string): string {
  if (/["%\r\n]/.test(value)) fail("standard user", `%${name}% has a character cmd would read as syntax; it can't be passed on`);
  return `set "${name}=${value}"`;
}

/** Prints what `file` gained since `from`; returns where it ends now. */
function stream(file: string, from: number): number {
  if (!existsSync(file)) return from;
  const size = statSync(file).size;
  if (size <= from) return from;
  const fd = openSync(file, "r");
  try {
    const chunk = Buffer.alloc(size - from);
    readSync(fd, chunk, 0, chunk.length, from);
    process.stdout.write(chunk);
  } finally {
    closeSync(fd);
  }
  return size;
}

await runCheck(async () => {
  if (process.platform !== "win32") fail("standard user", "this runs on Windows");
  const at = process.argv.indexOf("--");
  const command = at === -1 ? [] : process.argv.slice(at + 1);
  if (command.length === 0) fail("standard user", "usage: node scripts/windows/as-standard-user.ts [--minutes <n>] -- <program> [args...]");
  const flag = process.argv.indexOf("--minutes");
  const minutes = flag !== -1 && (at === -1 || flag < at) ? Number(process.argv[flag + 1]) : DEFAULT_MINUTES;
  if (!(minutes > 0)) fail("standard user", "--minutes needs a positive number");

  const dir = mkdtempSync(join(tmpdir(), "ghost-tv-standard-user-"));
  const log = join(dir, "output.log");
  const code = join(dir, "exit-code.txt");
  const script = join(dir, "run.cmd");
  const summaryLines = join(dir, "summary.md");
  const env = [...KEEP.flatMap((name) => (process.env[name] === undefined ? [] : [setLine(name, process.env[name] ?? "")])), setLine("GHOST_TV_SUMMARY", summaryLines)];
  writeFileSync(
    script,
    ["@echo off", ...env, `cd /d ${quoted(process.cwd())}`, `${command.map(quoted).join(" ")} > ${quoted(log)} 2>&1`, `echo %ERRORLEVEL% > ${quoted(code)}`, ""].join("\r\n"),
  );
  const started = run("runas.exe", ["/trustlevel:0x20000", `cmd.exe /d /c ${script}`]);
  console.log(`runas -> exit ${started.status}: ${started.stdout} ${started.stderr}`);
  if (started.status !== 0) fail("standard user", "runas couldn't start the command with a standard user's rights");
  const deadline = Date.now() + minutes * 60 * 1000;
  let shown = 0;
  let timedOut = false;
  // The command's output is shown, not obeyed: a line of it starting with `::` is no workflow
  // command while this token's stop is in force. Resumed whatever happens, before any error here.
  const token = randomUUID();
  console.log(`::stop-commands::${token}`);
  try {
    while (!existsSync(code)) {
      shown = stream(log, shown);
      if (Date.now() > deadline) {
        timedOut = true;
        break;
      }
      await new Promise<void>((done) => setTimeout(() => done(), 2000));
    }
    // The exit code is written once the output is complete.
    if (!timedOut) await new Promise<void>((done) => setTimeout(() => done(), 500));
    stream(log, shown);
  } finally {
    process.stdout.write(`\n::${token}::\n`);
  }
  if (timedOut) fail("standard user", `the command didn't finish within ${minutes} minutes (its output so far is above)`);
  const jobSummary = process.env["GITHUB_STEP_SUMMARY"];
  if (jobSummary !== undefined && jobSummary !== "" && existsSync(summaryLines)) appendFileSync(jobSummary, readFileSync(summaryLines, "utf8"));
  const status = Number.parseInt(readFileSync(code, "utf8").trim(), 10);
  if (status !== 0) fail("standard user", `the command exited ${Number.isNaN(status) ? "with no code" : status}; its output above names the failed check (its ::error:: lines show as text)`);
});
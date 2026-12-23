/** Running programs from the Windows checks, with what they printed. */
import { spawnSync } from "node:child_process";
import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export interface Ran {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly timedOut: boolean;
}

export function run(command: string, args: readonly string[], options: { env?: NodeJS.ProcessEnv; cwd?: string; timeoutMs?: number } = {}): Ran {
  const r = spawnSync(command, args, { encoding: "utf8", env: options.env ?? process.env, cwd: options.cwd, timeout: options.timeoutMs ?? 120_000, windowsHide: true });
  const timedOut = r.error !== undefined && "code" in r.error && r.error.code === "ETIMEDOUT";
  if (r.error !== undefined && !timedOut) return { status: null, stdout: "", stderr: `couldn't start ${command}: ${r.error.message}`, timedOut };
  return { status: r.status, stdout: r.stdout.trim(), stderr: r.stderr.trim(), timedOut };
}

/** A PowerShell script's output (Windows PowerShell, on every Windows), run from a file so it may
 * span lines. */
export function powershell(script: string): string {
  const dir = mkdtempSync(join(tmpdir(), "ghost-tv-ps-"));
  const file = join(dir, "check.ps1");
  writeFileSync(file, script);
  try {
    const r = run("powershell.exe", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", file]);
    if (r.status !== 0) throw new Error(`PowerShell failed (${r.status}): ${r.stderr || r.stdout}`);
    return r.stdout;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** A check that failed: thrown by [`fail`], so cleanups in `finally` blocks run. */
export class CheckFailure extends Error {}

export function fail(check: string, message: string): never {
  console.error(`::error::${check}: ${message}`);
  throw new CheckFailure(`${check}: ${message}`);
}

/** Runs a script's checks; the one place it exits: 1 when a check failed (after every `finally`
 * inside `body` has run). Other errors propagate as they are. */
export async function runCheck(body: () => Promise<void>): Promise<void> {
  try {
    await body();
  } catch (error) {
    if (error instanceof CheckFailure) process.exit(1);
    throw error;
  }
}

export function step(what: string): void {
  console.log(`\n== ${what}`);
}

/** The flag that lets a check run outside CI: it changes this Windows account. */
export const THROWAWAY = "--on-a-throwaway-machine";

/**
 * Stops `check` unless this is CI (`CI=true`) or `--on-a-throwaway-machine` was given: it installs
 * into, uninstalls from or starts ghost-tv in this account, and may replace or delete its sign-ins.
 */
export function requireThrowawayMachine(check: string): void {
  if (process.env["CI"] === "true" || process.argv.includes(THROWAWAY)) return;
  fail(check, `this changes this Windows account's ghost-tv install, settings and sign-ins. It runs in CI (CI=true); on a machine you can throw away, add ${THROWAWAY}. Nothing was changed.`);
}

/** A line in the job's summary, when there is one (GHOST_TV_SUMMARY under as-standard-user.ts). */
export function summary(line: string): void {
  const file = process.env["GHOST_TV_SUMMARY"] ?? process.env["GITHUB_STEP_SUMMARY"];
  if (file !== undefined && file !== "") appendFileSync(file, `${line}\n`);
}

/** What `adminWrites` tried, and whether each worked. */
export interface AdminWrites {
  readonly probeKey: string;
  readonly keyWritten: boolean;
  readonly probeDir: string;
  readonly dirWritten: boolean;
}

/** Tries what only an administrator may write (a key under HKLM\Software, a folder in Program
 * Files, not ProgramData, which a standard user may write too), undoing either if it worked. */
export function adminWrites(): AdminWrites {
  const probeKey = String.raw`HKLM\Software\GhostTvSmokeProbe`;
  const keyWritten = run("reg.exe", ["add", probeKey, "/f"]).status === 0;
  if (keyWritten) run("reg.exe", ["delete", probeKey, "/f"]);
  const probeDir = join(process.env["ProgramFiles"] ?? String.raw`C:\Program Files`, "ghost-tv-smoke-probe");
  let dirWritten = false;
  try {
    mkdirSync(probeDir);
    dirWritten = true;
    rmSync(probeDir, { recursive: true, force: true });
  } catch {
    dirWritten = false;
  }
  return { probeKey, keyWritten, probeDir, dirWritten };
}

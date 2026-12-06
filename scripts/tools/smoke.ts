/**
 * The Tools workflow's smoke test: yt-dlp resolves each video the way the app does
 * (`resolve.rs`: the fast `visionos` client, then the default clients with QuickJS-NG for
 * YouTube's challenges), and Streamlink finds streams on the channels. The same checks run with a
 * baseline build (the one listed now, else the pinned one), so a failure that both share is the
 * runner's network, not the new build.
 *
 * Each check is **pass**, **inconclusive** (YouTube's bot check or "unavailable", an offline
 * Twitch channel, or a failure the baseline shares) or **broken** (anything else: extraction or
 * challenge errors, crashes, timeouts). The result is `pass` with at least one pass per yt-dlp
 * client and for Streamlink and nothing broken; `broken` if anything is; else `inconclusive`
 * (not published, not a failure: the next run tries again). A check the new build fails but the
 * baseline passes is run once more, and counts as broken if it fails again.
 *
 * This runs inside the smoke job's container (scripts/tools/contained.sh), never on the runner;
 * smoke-result.ts reads what it wrote. It is a check that a build works, not a security control:
 * a malicious build could fake a pass.
 *
 * Usage: node scripts/tools/smoke.ts --config <tools.config.json> --yt-dlp <exe> \
 *          --streamlink <exe> --qjs <qjs> [--baseline-yt-dlp <exe>] [--baseline-streamlink <exe>]
 *          [--timeout <seconds per check, 60>] [--results <file>]
 */
import { spawnSync } from "node:child_process";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { decodeConfig } from "./lib.ts";

const Video = Schema.Struct({ id: Schema.String, formats: Schema.Array(Schema.Struct({ format_id: Schema.String })) });
const Streams = Schema.Struct({ streams: Schema.Record(Schema.String, Schema.Struct({ type: Schema.String })) });
/** `--json` reports failures on stdout. */
const Failure = Schema.Struct({ error: Schema.String });

export type Outcome = "pass" | "inconclusive" | "broken";
export type Group = "fast" | "default" | "streamlink";

export interface Check {
  readonly key: string;
  readonly group: Group;
  readonly name: string;
  readonly outcome: Outcome;
  readonly detail: string;
}

/** What blocked or offline looks like: the service refusing this machine, not the tool failing. */
const ENVIRONMENT = [
  /Sign in to confirm you(’|')re not a bot/i,
  /Video unavailable/i,
  /This video is unavailable/i,
  /This content isn(’|')t available/i,
  /No playable streams found/i,
];

export function classify(ok: boolean, detail: string): Outcome {
  if (ok) return "pass";
  return ENVIRONMENT.some((p) => p.test(detail)) ? "inconclusive" : "broken";
}

/** A broken check the baseline also fails isn't the new build's fault. */
export function compare(check: Check, baseline: Check | undefined): Check {
  if (check.outcome !== "broken" || baseline === undefined || baseline.outcome === "pass") return check;
  return { ...check, outcome: "inconclusive", detail: `${check.detail} (the baseline fails too: ${baseline.detail})` };
}

export function gate(results: readonly Check[]): Outcome {
  if (results.some((c) => c.outcome === "broken")) return "broken";
  const passes = (g: Group) => results.some((c) => c.group === g && c.outcome === "pass");
  return passes("fast") && passes("default") && passes("streamlink") ? "pass" : "inconclusive";
}

/** What yt-dlp's `-J` printed for `id`: the video, with formats. */
export function videoResolved(stdout: string, id: string): string | null {
  try {
    const video = Schema.decodeUnknownSync(Video)(JSON.parse(stdout));
    if (video.id !== id) return `it answered for ${video.id}`;
    return video.formats.length > 0 ? null : "it found no formats";
  } catch (error) {
    return `its output isn't a video (${String(error).slice(0, 200)})`;
  }
}

/** What `streamlink --json` printed: at least one stream. */
export function streamsFound(stdout: string): string | null {
  try {
    const found = Schema.decodeUnknownSync(Streams)(JSON.parse(stdout));
    return Object.keys(found.streams).length > 0 ? null : "no streams";
  } catch (error) {
    return `its output has no streams (${String(error).slice(0, 200)})`;
  }
}

/** The message a tool's `--json` output carries, if it is a failure. */
export function jsonError(stdout: string): string | undefined {
  try {
    return Schema.decodeUnknownSync(Failure)(JSON.parse(stdout)).error;
  } catch {
    return undefined;
  }
}

export interface ToolRun {
  readonly ok: boolean;
  readonly stdout: string;
  readonly error: string;
}

/** The tools get no CI variables (the step summary, outputs, tokens): only what they need. */
function toolEnv(): NodeJS.ProcessEnv {
  const keep = ["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "SSL_CERT_FILE"];
  return Object.fromEntries(keep.flatMap((k) => (process.env[k] === undefined ? [] : [[k, process.env[k]]])));
}

/** Runs a tool for one check. At the timeout it is killed outright: a tool can ignore SIGTERM. */
export function runTool(exe: string, args: readonly string[], timeoutSeconds: number): ToolRun {
  const result = spawnSync(exe, args, { encoding: "utf8", timeout: timeoutSeconds * 1000, killSignal: "SIGKILL", maxBuffer: 64 << 20, env: toolEnv() });
  const lastError = result.stderr.split("\n").filter((l) => l.trim() !== "").at(-1) ?? jsonError(result.stdout) ?? "";
  const error = result.error?.message ?? (result.status === 0 ? "" : `exit ${result.status ?? result.signal}: ${lastError}`);
  return { ok: result.status === 0, stdout: result.stdout, error };
}

/** One check, as both builds run it. */
interface Spec {
  readonly key: string;
  readonly group: Group;
  readonly name: string;
  readonly run: (build: Build) => Check;
}

/** The programs one build runs. */
export interface Build {
  readonly ytdlp: string;
  readonly streamlink: string;
}

function specs(configPath: string, qjs: string, timeoutSeconds: number): Spec[] {
  const config = decodeConfig(readFileSync(configPath, "utf8"));
  const common = ["--ignore-config", "-J", "--no-warnings", "--no-playlist", "--socket-timeout", "10"];
  const found: Spec[] = [];
  for (const id of config.smoke.videos) {
    for (const [group, name, args] of [
      ["fast", `yt-dlp ${id}, fast client`, ["--extractor-args", "youtube:player_client=visionos", ...common, "--", id]],
      ["default", `yt-dlp ${id}, default clients with QuickJS-NG`, ["--js-runtimes", `quickjs:${qjs}`, ...common, "--", id]],
    ] as const) {
      const key = `${group}:${id}`;
      found.push({
        key,
        group,
        name,
        run: (build) => {
          const run = runTool(build.ytdlp, args, timeoutSeconds);
          const problem = run.ok ? videoResolved(run.stdout, id) : run.error;
          return { key, group, name, outcome: classify(problem === null, problem ?? ""), detail: problem ?? "resolved" };
        },
      });
    }
  }
  for (const channel of config.smoke.channels) {
    const key = `streamlink:${channel}`;
    const name = `streamlink ${channel}`;
    found.push({
      key,
      group: "streamlink",
      name,
      run: (build) => {
        const run = runTool(build.streamlink, ["--json", `twitch.tv/${channel}`], timeoutSeconds);
        const problem = run.ok ? streamsFound(run.stdout) : run.error;
        return { key, group: "streamlink", name, outcome: classify(problem === null, problem ?? ""), detail: problem ?? "streams found" };
      },
    });
  }
  return found;
}

export function runChecks(configPath: string, ytdlp: string, streamlink: string, qjs: string, timeoutSeconds: number): Check[] {
  return specs(configPath, qjs, timeoutSeconds).map((spec) => spec.run({ ytdlp, streamlink }));
}

/** A row of the summary: the new build's check beside the baseline's. */
export interface Row {
  readonly check: Check;
  readonly baseline: string;
}

/** Runs each check on the new build and the baseline, one after the other, calling `done` after
 * each with every row so far. A check the new build doesn't pass but the baseline does is run
 * once more on the new build; failing again, it's broken: a regression, not a block. */
export function runBoth(configPath: string, qjs: string, timeoutSeconds: number, fresh: Build, baseline: Build | null, done: (rows: readonly Row[]) => void): Row[] {
  const rows: Row[] = [];
  for (const spec of specs(configPath, qjs, timeoutSeconds)) {
    let check = spec.run(fresh);
    const base = baseline === null ? undefined : spec.run(baseline);
    if (check.outcome === "inconclusive" && base?.outcome === "pass") {
      const again = spec.run(fresh);
      check = again.outcome === "pass" ? again : { ...again, outcome: "broken", detail: `${again.detail} (twice; the baseline passes it: a regression)` };
    }
    rows.push({ check: compare(check, base), baseline: base === undefined ? "not run" : `${base.outcome}: ${base.detail}` });
    done(rows);
  }
  return rows;
}

/** A table cell from text the container wrote: no control characters (no line breaks, carriage
 * returns or escapes, so nothing starts a line of the log), pipes escaped, at most 300 characters. */
export function cell(text: string): string {
  return text.replaceAll(/[\p{Cc}\u2028\u2029]/gu, " ").replaceAll("|", "\\|").slice(0, 300);
}

/** The summary table. */
export function table(rows: readonly Row[]): string {
  const lines = rows.map((r) => `| ${r.check.outcome} | ${cell(r.check.name)} | ${cell(r.check.detail)} | ${cell(r.baseline)} |`);
  return ["| Outcome | Check | New build | Baseline |", "| --- | --- | --- | --- |", ...lines].join("\n");
}

export const VERDICTS = {
  pass: "**pass**: at least one pass per yt-dlp client and for Streamlink, nothing broken.",
  inconclusive: "**inconclusive**: nothing broken, but not enough passed (YouTube or Twitch refused this runner, or the channels were offline). Not published this run; the next run tries again.",
  broken: "**broken**: a check failed in a way the baseline doesn't, or the results are missing or malformed. Not published.",
} satisfies Readonly<Record<Outcome, string>>;

function need(value: string | undefined, flag: string): string {
  if (value === undefined) {
    console.error(`smoke: ${flag} is required`);
    process.exit(2);
  }
  return value;
}

/** Runs in the smoke container: writes `--results` after every check (so a run cut short still
 * leaves what it found), and prints the table. The host reads the file as untrusted data
 * (smoke-result.ts). */
if (import.meta.main) {
  const { values } = parseArgs({
    options: {
      config: { type: "string" },
      "yt-dlp": { type: "string" },
      streamlink: { type: "string" },
      qjs: { type: "string" },
      "baseline-yt-dlp": { type: "string" },
      "baseline-streamlink": { type: "string" },
      timeout: { type: "string" },
      results: { type: "string" },
    },
  });
  const results = values.results;
  const fresh = { ytdlp: need(values["yt-dlp"], "--yt-dlp"), streamlink: need(values.streamlink, "--streamlink") };
  const baseYtdlp = values["baseline-yt-dlp"];
  const baseStreamlink = values["baseline-streamlink"];
  const baseline = baseYtdlp !== undefined && baseStreamlink !== undefined ? { ytdlp: baseYtdlp, streamlink: baseStreamlink } : null;
  const rows = runBoth(need(values.config, "--config"), need(values.qjs, "--qjs"), Number(values.timeout ?? "60"), fresh, baseline, (sofar) => {
    if (results !== undefined) {
      writeFileSync(`${results}.tmp`, `${JSON.stringify({ rows: sofar })}\n`);
      renameSync(`${results}.tmp`, results);
    }
  });
  console.log(`${table(rows)}\n\nResult: ${VERDICTS[gate(rows.map((r) => r.check))]}`);
}
/**
 * The Tools workflow's smoke test, run before a list is published: yt-dlp resolves each video
 * the way the app does (`resolve.rs`: the fast `visionos` client, then the default clients with
 * QuickJS-NG for YouTube's challenges), and Streamlink finds streams for one of the channels.
 * Any failure blocks the list. The videos and channels are in tools.config.json.
 *
 * Usage: node scripts/tools/smoke.ts --config <tools.config.json> --yt-dlp <exe> \
 *          --streamlink <exe> --qjs <qjs> [--timeout <seconds>]
 */
import { spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { decodeConfig } from "./lib.ts";

const Video = Schema.Struct({ id: Schema.String, formats: Schema.Array(Schema.Struct({ format_id: Schema.String })) });
const Streams = Schema.Struct({ streams: Schema.Record(Schema.String, Schema.Struct({ type: Schema.String })) });
/** `--json` reports failures on stdout. */
const Failure = Schema.Struct({ error: Schema.String });

export interface Check {
  readonly name: string;
  readonly ok: boolean;
  readonly detail: string;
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

interface ToolRun {
  readonly ok: boolean;
  readonly stdout: string;
  readonly error: string;
}

/** The message a tool's `--json` output carries, if it is a failure. */
export function jsonError(stdout: string): string | undefined {
  try {
    return Schema.decodeUnknownSync(Failure)(JSON.parse(stdout)).error;
  } catch {
    return undefined;
  }
}

function runTool(exe: string, args: readonly string[], timeoutSeconds: number): ToolRun {
  const result = spawnSync(exe, args, { encoding: "utf8", timeout: timeoutSeconds * 1000, maxBuffer: 64 << 20 });
  const lastError = result.stderr.split("\n").filter((l) => l.trim() !== "").at(-1) ?? jsonError(result.stdout) ?? "";
  const error = result.error?.message ?? (result.status === 0 ? "" : `exit ${result.status ?? result.signal}: ${lastError}`);
  return { ok: result.status === 0, stdout: result.stdout, error };
}

export function smoke(configPath: string, ytdlp: string, streamlink: string, qjs: string, timeoutSeconds: number): Check[] {
  const config = decodeConfig(readFileSync(configPath, "utf8"));
  const checks: Check[] = [];
  const common = ["--ignore-config", "-J", "--no-warnings", "--no-playlist", "--socket-timeout", "10"];
  for (const id of config.smoke.videos) {
    for (const [name, args] of [
      [`yt-dlp ${id}, fast client`, ["--extractor-args", "youtube:player_client=visionos", ...common, "--", id]],
      [`yt-dlp ${id}, default clients with QuickJS-NG`, ["--js-runtimes", `quickjs:${qjs}`, ...common, "--", id]],
    ] as const) {
      const run = runTool(ytdlp, args, timeoutSeconds);
      const problem = run.ok ? videoResolved(run.stdout, id) : run.error;
      checks.push({ name, ok: problem === null, detail: problem ?? "resolved" });
    }
  }
  const tried: string[] = [];
  let live = false;
  for (const channel of config.smoke.channels) {
    const run = runTool(streamlink, ["--json", `twitch.tv/${channel}`], timeoutSeconds);
    const problem = run.ok ? streamsFound(run.stdout) : run.error;
    tried.push(`${channel}: ${problem ?? "streams found"}`);
    if (problem === null) {
      live = true;
      break;
    }
  }
  checks.push({ name: "streamlink --json on a live channel", ok: live, detail: tried.join("; ") || "no channels configured" });
  return checks;
}

function need(value: string | undefined, flag: string): string {
  if (value === undefined) {
    console.error(`smoke: ${flag} is required`);
    process.exit(2);
  }
  return value;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { config: { type: "string" }, "yt-dlp": { type: "string" }, streamlink: { type: "string" }, qjs: { type: "string" }, timeout: { type: "string" } } });
  const checks = smoke(need(values.config, "--config"), need(values["yt-dlp"], "--yt-dlp"), need(values.streamlink, "--streamlink"), need(values.qjs, "--qjs"), Number(values.timeout ?? "120"));
  const lines = checks.map((c) => `| ${c.ok ? "pass" : "FAIL"} | ${c.name} | ${c.detail.replaceAll("|", "\\|")} |`);
  const table = ["| | Check | Result |", "| --- | --- | --- |", ...lines].join("\n");
  console.log(table);
  if (process.env["GITHUB_STEP_SUMMARY"]) appendFileSync(process.env["GITHUB_STEP_SUMMARY"], `### Smoke test\n\n${table}\n\n`);
  if (checks.some((c) => !c.ok)) {
    console.error("smoke: a check failed, so this list isn't published. If YouTube or Twitch blocks the runner rather than the tool failing, rerun with smoke: skip (docs/releasing.md).");
    process.exit(1);
  }
}
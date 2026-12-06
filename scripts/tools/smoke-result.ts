/**
 * Reads the smoke container's results (smoke.ts `--results`) on the runner, as untrusted data. The
 * file is opened without following a link and without blocking, and read only if it is a regular
 * file of at most 1 MiB; anything else, or a file that is malformed or says more than pass /
 * inconclusive / broken per check, makes the result `broken`. Why is said in fixed words: none of
 * the file's bytes, nor a parser's message quoting them, is printed. Decides the result here rather
 * than trusting the container's, writes the summary table (every cell stripped of control
 * characters) and `result=` for the publish job, and exits 1 when broken.
 *
 * When the result is inconclusive, this run had a new list to publish (`--changed`), and a release
 * has been listable, past its minimum age, for `--stall-hours` (`--pending-hours`, from
 * upstream.ts), updates have stalled: a publishing run exits 1 so the owner hears of it; a dry run
 * (a pull request, or publishing not turned on) only warns, since it publishes nothing anyway.
 *
 * Usage: node scripts/tools/smoke-result.ts --results <results.json> [--changed true|false] \
 *          [--pending-hours <hours>] [--stall-hours <hours>] [--publishing true|false]
 */
import { appendFileSync, closeSync, constants, fstatSync, openSync, readSync } from "node:fs";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { type Check, type Outcome, type Row, VERDICTS, gate, table } from "./smoke.ts";

const MAX_ROWS = 200;
const MAX_TEXT = 2000;
export const MAX_RESULTS_BYTES = 1 << 20;

/** A file the container left: its text, or why it isn't read (in fixed words). */
export type Read = { readonly ok: true; readonly text: string } | { readonly ok: false; readonly problem: string };

/** Reads `path` only if it is a regular file of at most `limit` bytes: never through a link, and
 * never waiting on a FIFO or device. */
export function readUntrusted(path: string, limit = MAX_RESULTS_BYTES): Read {
  let fd: number;
  try {
    fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch (error) {
    const code = error instanceof Error && "code" in error ? error.code : "";
    if (code === "ENOENT") return { ok: false, problem: "the container wrote no results" };
    if (code === "ELOOP") return { ok: false, problem: "the results file is a link" };
    return { ok: false, problem: "the results file can't be opened" };
  }
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile()) return { ok: false, problem: "the results file isn't a regular file" };
    if (stat.size > limit) return { ok: false, problem: "the results file is too large" };
    const buffer = Buffer.alloc(limit + 1);
    let length = 0;
    for (let n = 1; n > 0 && length <= limit; length += n) n = readSync(fd, buffer, length, limit + 1 - length, null);
    if (length > limit) return { ok: false, problem: "the results file is too large" };
    return { ok: true, text: buffer.subarray(0, length).toString("utf8") };
  } catch {
    return { ok: false, problem: "the results file can't be read" };
  } finally {
    closeSync(fd);
  }
}

const Results = Schema.Struct({
  rows: Schema.Array(
    Schema.Struct({
      check: Schema.Struct({
        key: Schema.String,
        group: Schema.Literals(["fast", "default", "streamlink"]),
        name: Schema.String,
        outcome: Schema.Literals(["pass", "inconclusive", "broken"]),
        detail: Schema.String,
      }),
      baseline: Schema.String,
    }),
  ),
});

/** What the container's file says: its rows, or why they can't be used. */
export type Parsed = { readonly ok: true; readonly rows: Row[] } | { readonly ok: false; readonly problem: string };

/** The rows the container reported, or why they can't be used. */
export function parseResults(text: string): Parsed {
  try {
    const parsed = Schema.decodeUnknownSync(Results, { onExcessProperty: "error" })(JSON.parse(text));
    if (parsed.rows.length === 0 || parsed.rows.length > MAX_ROWS) return { ok: false, problem: `${parsed.rows.length} rows` };
    const keys = new Set<string>();
    for (const { check, baseline } of parsed.rows) {
      if ([check.key, check.name, check.detail, baseline].some((t) => t.length > MAX_TEXT)) return { ok: false, problem: "a field is too long" };
      if (keys.has(check.key)) return { ok: false, problem: "a check appears twice" };
      keys.add(check.key);
    }
    return { ok: true, rows: parsed.rows.map((r) => ({ check: { ...r.check }, baseline: r.baseline })) };
  } catch {
    // The parser's message would quote the file.
    return { ok: false, problem: "not the results format" };
  }
}

/** The run's result, decided from what the container wrote. */
export interface Decision {
  readonly result: Outcome;
  readonly rows: readonly Row[];
  readonly problem: string | null;
}

export function decide(read: Read): Decision {
  if (!read.ok) return { result: "broken", rows: [], problem: read.problem };
  const parsed = parseResults(read.text);
  if (!parsed.ok) return { result: "broken", rows: [], problem: parsed.problem };
  return { result: gate(parsed.rows.map((r): Check => r.check)), rows: parsed.rows, problem: null };
}

/** Whether to tell the owner: nothing passes, there was something new to publish, and a release
 * has been listable this long. */
export function stalled(result: Outcome, changed: boolean, pendingHours: number, stallHours: number): boolean {
  return result === "inconclusive" && changed && pendingHours >= stallHours;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { results: { type: "string" }, changed: { type: "string" }, "pending-hours": { type: "string" }, "stall-hours": { type: "string" }, publishing: { type: "string" } } });
  const publishing = values.publishing === "true";
  const { result, rows, problem } = decide(readUntrusted(values.results ?? ""));
  const pending = Number(values["pending-hours"] ?? "0");
  const stall = Number(values["stall-hours"] ?? "48");
  const lines = [`### Smoke test`, "", rows.length > 0 ? table(rows) : `No usable results: ${problem ?? "none"}.`, "", `Result: ${VERDICTS[result]}`];
  const halted = stalled(result, values.changed === "true", pending, stall);
  if (halted) lines.push("", `**Updates have stalled:** a release not yet listed has been listable for ${pending.toFixed(0)} h (over ${stall} h), and every smoke test since was inconclusive.`);
  console.log(lines.join("\n"));
  if (process.env["GITHUB_STEP_SUMMARY"]) appendFileSync(process.env["GITHUB_STEP_SUMMARY"], `${lines.join("\n")}\n\n`);
  if (process.env["GITHUB_OUTPUT"]) appendFileSync(process.env["GITHUB_OUTPUT"], `result=${result}\n`);
  if (halted && !publishing) {
    console.error(`::warning::yt-dlp and Streamlink updates would count as stalled (a release has been listable for ${pending.toFixed(0)} h and every check was inconclusive); this dry run doesn't fail for it.`);
  } else if (halted) {
    console.error(`::error::yt-dlp and Streamlink updates have stalled: a release has been listable for ${pending.toFixed(0)} h, and the smoke test can't reach YouTube or Twitch from the runners. Run the Tools workflow by hand with smoke: skip after checking the release, or smoke-test from elsewhere (docs/releasing.md).`);
    process.exit(1);
  }
  if (result === "broken") process.exit(1);
}
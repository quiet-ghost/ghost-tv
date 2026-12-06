/**
 * Reads the smoke container's results (smoke.ts `--results`) on the runner, as untrusted data: a
 * file that is missing, malformed, or says more than pass / inconclusive / broken per check makes
 * the result `broken`. Decides the result here rather than trusting the container's, writes the
 * summary table and `result=` for the publish job, and exits 1 when broken.
 *
 * When the result is inconclusive and the newest upstream release not yet listed is older than
 * `--stall-hours`, updates have stalled: a publishing run exits 1 so the owner hears of it; a dry
 * run (a pull request, or publishing not turned on) only warns, since it publishes nothing anyway.
 *
 * Usage: node scripts/tools/smoke-result.ts --results <results.json> \
 *          [--pending-hours <hours>] [--stall-hours <hours>] [--publishing true|false]
 */
import { appendFileSync, existsSync, readFileSync, statSync } from "node:fs";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { type Check, type Outcome, type Row, VERDICTS, gate, table } from "./smoke.ts";

const MAX_ROWS = 200;
const MAX_TEXT = 2000;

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
      if (keys.has(check.key)) return { ok: false, problem: `${check.key} twice` };
      keys.add(check.key);
    }
    return { ok: true, rows: parsed.rows.map((r) => ({ check: { ...r.check }, baseline: r.baseline })) };
  } catch (error) {
    return { ok: false, problem: `not the results format (${String(error).slice(0, 300)})` };
  }
}

/** The run's result, decided from what the container wrote. */
export interface Decision {
  readonly result: Outcome;
  readonly rows: readonly Row[];
  readonly problem: string | null;
}

export function decide(text: string | null): Decision {
  if (text === null) return { result: "broken", rows: [], problem: "the container wrote no results" };
  const parsed = parseResults(text);
  if (!parsed.ok) return { result: "broken", rows: [], problem: parsed.problem };
  return { result: gate(parsed.rows.map((r): Check => r.check)), rows: parsed.rows, problem: null };
}

/** Whether to tell the owner: nothing passes, and a release has been waiting this long. */
export function stalled(result: Outcome, pendingHours: number, stallHours: number): boolean {
  return result === "inconclusive" && pendingHours >= stallHours;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { results: { type: "string" }, "pending-hours": { type: "string" }, "stall-hours": { type: "string" }, publishing: { type: "string" } } });
  const publishing = values.publishing === "true";
  const path = values.results ?? "";
  const text = existsSync(path) && statSync(path).size <= 1 << 20 ? readFileSync(path, "utf8") : null;
  const { result, rows, problem } = decide(text);
  const pending = Number(values["pending-hours"] ?? "0");
  const stall = Number(values["stall-hours"] ?? "48");
  const lines = [`### Smoke test`, "", rows.length > 0 ? table(rows) : `No usable results: ${problem ?? "none"}.`, "", `Result: ${VERDICTS[result]}`];
  const halted = stalled(result, pending, stall);
  if (halted) lines.push("", `**Updates have stalled:** the newest release not yet listed came out ${pending.toFixed(0)} h ago (over ${stall} h), and every smoke test since was inconclusive.`);
  console.log(lines.join("\n"));
  if (process.env["GITHUB_STEP_SUMMARY"]) appendFileSync(process.env["GITHUB_STEP_SUMMARY"], `${lines.join("\n")}\n\n`);
  if (process.env["GITHUB_OUTPUT"]) appendFileSync(process.env["GITHUB_OUTPUT"], `result=${result}\n`);
  if (halted && !publishing) {
    console.error(`::warning::yt-dlp and Streamlink updates would count as stalled (a release has waited ${pending.toFixed(0)} h and every check was inconclusive); this dry run doesn't fail for it.`);
  } else if (halted) {
    console.error(`::error::yt-dlp and Streamlink updates have stalled: a release has waited ${pending.toFixed(0)} h, and the smoke test can't reach YouTube or Twitch from the runners. Run the Tools workflow by hand with smoke: skip after checking the release, or smoke-test from elsewhere (docs/releasing.md).`);
    process.exit(1);
  }
  if (result === "broken") process.exit(1);
}
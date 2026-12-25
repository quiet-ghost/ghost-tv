/** Read-only calls of GitHub's API through `gh` (GH_TOKEN set), for the dev channel's scripts. */
import { spawnSync } from "node:child_process";

export type Answer =
  | { readonly ok: true; readonly body: string }
  /** `missing`: GitHub's 404, the one failure that means "there is none". */
  | { readonly ok: false; readonly missing: boolean; readonly error: string };

export function ghApi(endpoint: string): Answer {
  const run = spawnSync("gh", ["api", endpoint], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024, timeout: 120_000 });
  if (run.status === 0) return { ok: true, body: run.stdout };
  const error = (run.error?.message ?? run.stderr).trim();
  return { ok: false, missing: /HTTP 404/.test(error), error };
}

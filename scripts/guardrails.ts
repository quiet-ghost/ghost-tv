/**
 * Runs every cheap guardrail and exits 1 if any failed: arch-check.ts (crate layers, unsafe
 * allowlist, one rune rev, …) and file-size.ts. The slow checks (build, clippy, tests,
 * snap-diff.ts) stay separate; CI runs them (.github/workflows/ci.yml).
 *
 * Usage: node scripts/guardrails.ts   (or scripts/guardrails.sh, or npm run guardrails)
 */
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { root } from "./lib/repo.ts";

const checks = ["arch-check.ts", "file-size.ts"];
let failed = 0;
for (const check of checks) {
  console.log(`── ${check}`);
  const run = spawnSync(process.execPath, [join(root, "scripts", check)], { cwd: root, stdio: "inherit" });
  if (run.status !== 0) failed += 1;
}
console.log(failed === 0 ? "guardrails: all passed" : `guardrails: ${failed} of ${checks.length} failed`);
process.exit(failed === 0 ? 0 : 1);

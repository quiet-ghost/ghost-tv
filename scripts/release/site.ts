/**
 * Writes the site's release.json from the latest published release of the repository, so the
 * download page and the updater offer the same files (scripts/release/site-data.ts says how). The
 * Site workflow runs it before each deploy; on any failure nothing is written and it exits 1, so
 * the deploy stops and the live site keeps what it shows.
 *
 * Usage: node scripts/release/site.ts --repo <owner/name> --out <release.json> [--expect <X.Y.Z>]
 * With --expect it waits about a minute for GitHub to report that version as latest, and exits 3,
 * writing nothing, when a newer release is already the latest (nothing to deploy for that version).
 * Reads GHOST_TV_UPDATE_PUBKEY and GHOST_TV_UPDATE_PUBKEY_SPARE (the keys built into the app),
 * GH_TOKEN (optional) and GITHUB_API_URL (default https://api.github.com).
 */
import { writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { github, publicKeys, serialize, siteReleaseWhenLatest } from "./site-data.ts";

/** The exit status for "a newer release is already the latest": not a fault. */
const SUPERSEDED = 3;
const usage = "usage: node scripts/release/site.ts --repo <owner/name> --out <release.json> [--expect <X.Y.Z>]";
const { values } = parseArgs({ options: { repo: { type: "string" }, out: { type: "string" }, expect: { type: "string" } } });
const { repo, out, expect } = values;
if (repo === undefined || out === undefined) {
  console.error(`site: ${usage}`);
  process.exit(2);
}

const sources = github({
  api: (process.env["GITHUB_API_URL"] ?? "https://api.github.com").replace(/\/+$/, ""),
  repo,
  token: process.env["GH_TOKEN"],
  keys: publicKeys([process.env["GHOST_TV_UPDATE_PUBKEY"], process.env["GHOST_TV_UPDATE_PUBKEY_SPARE"]]),
});
const release = await siteReleaseWhenLatest(repo, sources, expect);
if (!release.ok && release.superseded === true) {
  console.log(`site: ${release.error} ${out} was not written.`);
  process.exit(SUPERSEDED);
}
if (!release.ok) {
  console.error(`site: ${release.error} ${out} was not written, so this run deploys nothing and the live site keeps the downloads it shows. Fix the cause, then run the Site workflow again (docs/releasing.md).`);
  process.exit(1);
}
writeFileSync(out, serialize(release.value));
const { version, downloads } = release.value;
console.log(version === null ? `site: ${out} names no release yet ("Coming soon")` : `site: ${out} offers ${version} for ${downloads.map((d) => d.platform).join(", ")}`);

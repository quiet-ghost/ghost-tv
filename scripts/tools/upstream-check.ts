/**
 * The checks upstream.ts makes on what yt-dlp and Streamlink publish, apart so they can be tested
 * without the network: a release's state, its assets, its age, and yt-dlp's signed checksums.
 * Each throws with what was wrong.
 */
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Schema } from "effect";
import { parseSums } from "./lib.ts";

export const Release = Schema.Struct({
  tag_name: Schema.String,
  html_url: Schema.String,
  draft: Schema.Boolean,
  prerelease: Schema.Boolean,
  immutable: Schema.optionalKey(Schema.Boolean),
  published_at: Schema.NullOr(Schema.String),
  assets: Schema.Array(Schema.Struct({ name: Schema.String, size: Schema.Number, digest: Schema.NullOr(Schema.String), browser_download_url: Schema.String })),
});
export type Release = typeof Release.Type;
export type Asset = Release["assets"][number];

/** Published, not a draft or prerelease, and immutable, so its files can't change later. */
export function checkRelease(repo: string, rel: Release): void {
  if (rel.draft || rel.prerelease) throw new Error(`${repo} ${rel.tag_name} is a draft or a prerelease; only stable releases are listed.`);
  if (rel.immutable !== true) throw new Error(`${repo} ${rel.tag_name} isn't an immutable release, so its files could change after this check.`);
}

/** The one asset named `name`. */
export function onlyAsset(rel: Release, name: string): Asset {
  const found = rel.assets.filter((a) => a.name === name);
  const [only, ...more] = found;
  if (only === undefined || more.length > 0) throw new Error(`${rel.html_url} has ${found.length === 0 ? "no" : String(found.length)} ${name}.`);
  return only;
}

/** Hours since `rel` was published; a release without a date counts as just published. */
export function ageHours(rel: Release, nowMs: number): number {
  const at = rel.published_at === null ? Number.NaN : Date.parse(rel.published_at);
  return Number.isNaN(at) ? 0 : (nowMs - at) / 3_600_000;
}

/** Which tag to list: the hold if there is one; else the latest (undefined) when it is at least
 * `minimum` hours old or the age rule is waived; else `stays`, the version listed now. */
export function chooseTag(held: string | undefined, latestHours: number, minimum: number, waive: boolean, stays: () => string): string | undefined {
  if (held !== undefined) return held;
  if (waive || latestHours >= minimum) return undefined;
  return stays();
}

/** How long the newest release has been listable (past its minimum age, or at once when the rule
 * is waived) without the published list naming it, for the smoke test's stall warning; 0 when
 * the list names it, there is none, or the tool is held (a hold lists another tag on purpose). */
export function listableHours(newest: string | undefined, listed: string | undefined, held: string | undefined, latestHours: number, minimum: number, waive: boolean): number {
  if (held !== undefined || newest === undefined || newest === listed) return 0;
  return Math.max(0, latestHours - (waive ? 0 : minimum));
}

/** The same tag from both of Streamlink's build repositories. */
export function sameTag(linux: Release, windows: Release): void {
  if (linux.tag_name !== windows.tag_name) throw new Error(`Streamlink's builds differ: ${linux.tag_name} (Linux) and ${windows.tag_name} (Windows).`);
}

function gpg(home: string, args: readonly string[]): ReturnType<typeof spawnSync> {
  return spawnSync("gpg", ["--batch", "--status-fd", "1", ...args], { encoding: "utf8", env: { ...process.env, GNUPGHOME: home } });
}

/** yt-dlp's `SHA2-256SUMS` carries a good signature from `key`, whose fingerprint must be
 * `fingerprint`, and no bad one beside it. Returns the sums. */
export function verifySums(sums: string, signature: string, key: string, fingerprint: string): Map<string, string> {
  const home = mkdtempSync(join(tmpdir(), "ghost-tv-gpg-"));
  try {
    const imported = gpg(home, ["--import", key]);
    const keys = String(gpg(home, ["--with-colons", "--fingerprint"]).stdout)
      .split("\n")
      .filter((l) => l.startsWith("fpr:"))
      .map((l) => l.split(":")[9]);
    if (imported.status !== 0 || keys[0] !== fingerprint) throw new Error(`the key file holds ${keys[0] ?? "no key"}, not yt-dlp's ${fingerprint}.`);
    const result = gpg(home, ["--verify", signature, sums]);
    const status = String(result.stdout).split("\n");
    const bad = status.filter((l) => /^\[GNUPG:\] (BADSIG|ERRSIG|EXPSIG|EXPKEYSIG|REVKEYSIG) /.test(l));
    const good = status.filter((l) => l.startsWith("[GNUPG:] VALIDSIG ")).map((l) => l.split(" ").at(-1));
    if (result.status !== 0 || bad.length > 0 || good.length === 0 || good.some((f) => f !== fingerprint)) {
      throw new Error(`SHA2-256SUMS isn't signed by yt-dlp's key ${fingerprint} alone (gpg: ${[...bad, String(result.stderr).trim()].join("; ") || "no valid signature"}).`);
    }
    return parseSums(readFileSync(sums, "utf8"));
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}
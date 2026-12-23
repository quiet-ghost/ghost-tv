/**
 * The site's release.json, made when the site is deployed from the latest published GitHub
 * release: its update feed, verified with the update keys, gives every download's URL, size and
 * SHA-256 (the Windows setup's from the feed's `download` entry), and each must be an asset of
 * that release as GitHub reports it. With no published release yet it is NO_RELEASE, which the
 * page shows as "Coming soon". scripts/release/site.ts runs it; `Sources` is what it needs from
 * GitHub and minisign, so tests can stand in for both.
 */
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Schema } from "effect";
import { FEED, NEEDS_DOWNLOAD } from "./protocol.ts";

/**
 * A result or why there is none. `notYet` marks the one failure worth waiting out: the latest
 * release isn't the expected one yet (GitHub's API can lag a publish by a little). `superseded`
 * isn't a fault: a newer release than the expected one is already the latest, which the site
 * builds from, so there is nothing to deploy for the expected one.
 */
export type Outcome<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: string; readonly notYet?: true; readonly superseded?: true };

const ok = <T>(value: T): Outcome<T> => ({ ok: true, value });
const failed = <T>(error: string): Outcome<T> => ({ ok: false, error });
const notYet = <T>(error: string): Outcome<T> => ({ ok: false, error, notYet: true });
const superseded = <T>(error: string): Outcome<T> => ({ ok: false, error, superseded: true });

/** An X.Y.Z version's three numbers, or null. */
const versionNumbers = (v: string) => (/^\d+\.\d+\.\d+$/.test(v) ? v.split(".").map(Number) : null);

/** -1, 0 or 1 as `a` is older than, the same as or newer than `b` (X.Y.Z), or null if either isn't one. */
export function compareVersions(a: string, b: string): number | null {
  const [x, y] = [versionNumbers(a), versionNumbers(b)];
  if (x === null || y === null) return null;
  for (let i = 0; i < 3; i += 1) {
    const diff = (x[i] ?? 0) - (y[i] ?? 0);
    if (diff !== 0) return Math.sign(diff);
  }
  return 0;
}

/** What the page shows before the first release; also the committed apps/site/public/release.json. */
export const NO_RELEASE = { version: null, notes: null, downloads: [] } as const;

export interface Download {
  readonly platform: string;
  readonly file: string;
  readonly url: string;
  readonly sha256: string;
  readonly bytes: number;
}

export interface SiteRelease {
  readonly version: string;
  readonly notes: string;
  readonly downloads: readonly Download[];
}

/** release.json as written: two-space JSON and a final newline, like the committed placeholder. */
export function serialize(release: SiteRelease | typeof NO_RELEASE): string {
  return `${JSON.stringify(release, null, 2)}\n`;
}

/** A release asset as GitHub reports it. */
export interface Asset {
  readonly name: string;
  readonly size: number;
  /** `sha256:<hex>`, or null where GitHub reports none. */
  readonly digest: string | null;
  /** Where its bytes are downloaded from. */
  readonly url: string;
}

export interface GithubRelease {
  readonly tag: string;
  readonly assets: readonly Asset[];
}

export interface Sources {
  /** The latest published release, or null when the repository has none yet. */
  readonly latest: () => Promise<Outcome<GithubRelease | null>>;
  readonly download: (asset: Asset) => Promise<Outcome<Uint8Array>>;
  /** Whether `signature` is a good signature of `feed` by one of the update keys. */
  readonly verify: (feed: Uint8Array, signature: Uint8Array) => Promise<Outcome<void>>;
}

const File = Schema.Struct({ url: Schema.String, size: Schema.Number, sha256: Schema.String });

/** What this reads of the feed (scripts/release/feed.ts writes it). */
const Feed = Schema.Struct({
  schema: Schema.Literal(FEED.schema),
  app: Schema.Literal(FEED.app),
  channel: Schema.Literal(FEED.channel),
  version: Schema.String,
  notes_url: Schema.String,
  targets: Schema.Record(Schema.String, Schema.Struct({ ...File.fields, download: Schema.optional(File) })),
});

const PLATFORMS = new Map([
  ["linux-x86_64", "linux"],
  ["windows-x86_64", "windows"],
]);

/**
 * The release.json for the latest published release of `repo`. With `expect`, that release must
 * be version `expect` (the release workflow passes the version it just published).
 */
export async function siteRelease(repo: string, sources: Sources, expect?: string): Promise<Outcome<SiteRelease | typeof NO_RELEASE>> {
  const latest = await sources.latest();
  // Only an expected release is waited for; without one, "not latest yet" is a plain failure.
  if (!latest.ok) return expect === undefined ? failed(latest.error) : latest;
  const release = latest.value;
  if (release === null) {
    return expect === undefined ? ok(NO_RELEASE) : notYet(`GitHub reports no published release, but v${expect} was expected. If it was just published, run this again in a minute.`);
  }
  const { tag } = release;
  const asset = (name: string) => release.assets.find((a) => a.name === name);
  const feedAsset = asset("stable.json");
  const signatureAsset = asset("stable.json.minisig");
  if (feedAsset === undefined || signatureAsset === undefined) {
    return failed(`the latest release, ${tag}, has no ${feedAsset === undefined ? "stable.json" : "stable.json.minisig"}, so its downloads can't be checked.`);
  }
  const feedBytes = await sources.download(feedAsset);
  if (!feedBytes.ok) return feedBytes;
  const signature = await sources.download(signatureAsset);
  if (!signature.ok) return signature;
  const verified = await sources.verify(feedBytes.value, signature.value);
  if (!verified.ok) return failed(`${tag}'s stable.json: ${verified.error}`);

  const decoded = (() => {
    try {
      return ok(Schema.decodeUnknownSync(Feed)(JSON.parse(new TextDecoder().decode(feedBytes.value))));
    } catch (error) {
      return failed<typeof Feed.Type>(`${tag}'s stable.json verifies but isn't a ghost-tv stable feed (${String(error)}).`);
    }
  })();
  if (!decoded.ok) return decoded;
  const feed = decoded.value;
  if (tag !== `v${feed.version}`) return failed(`${tag}'s stable.json names version ${feed.version}; a release's feed must name its own version.`);
  if (expect !== undefined && compareVersions(feed.version, expect) === 1) {
    return superseded(`${tag} is already the latest release, newer than v${expect}; the site builds from it, so there is nothing to deploy for v${expect}.`);
  }
  if (expect !== undefined && feed.version !== expect) {
    return notYet(`the latest release is ${tag}, not v${expect}. If v${expect} was just published, GitHub may not report it as latest yet: run this again in a minute.`);
  }

  const downloads: Download[] = [];
  for (const [target, entry] of Object.entries(feed.targets)) {
    const platform = PLATFORMS.get(target);
    if (platform === undefined) return failed(`${tag}'s feed has a target the site doesn't show: ${target}.`);
    const file = entry.download ?? (NEEDS_DOWNLOAD.includes(target) ? null : entry);
    if (file === null) return failed(`${tag}'s feed offers ${target} without its download (the setup); the site would offer the update zip.`);
    const name = decodeURIComponent(file.url.slice(file.url.lastIndexOf("/") + 1));
    const where = `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(name)}`;
    if (file.url !== where) return failed(`${tag}'s feed names ${file.url} for ${target}, not a file of that release (${where}).`);
    if (!Number.isSafeInteger(file.size) || file.size <= 0 || !/^[0-9a-f]{64}$/.test(file.sha256)) {
      return failed(`${tag}'s feed gives ${name} an invalid size or SHA-256.`);
    }
    const published = asset(name);
    if (published === undefined) return failed(`${tag} has no ${name}, which its feed names for ${target}.`);
    if (published.size !== file.size) return failed(`${tag}'s ${name} is ${published.size} bytes; its signed feed says ${file.size}.`);
    if (published.digest !== null && published.digest !== `sha256:${file.sha256}`) {
      return failed(`${tag}'s ${name} has the digest ${published.digest} on GitHub; its signed feed says sha256:${file.sha256}.`);
    }
    downloads.push({ platform, file: name, url: file.url, sha256: file.sha256, bytes: file.size });
  }
  if (downloads.length === 0) return failed(`${tag}'s feed offers no download.`);
  return ok({ version: feed.version, notes: feed.notes_url, downloads });
}

/** How long `siteReleaseWhenLatest` waits out a lagging "latest". */
export interface Patience {
  readonly tries: number;
  readonly delayMs: number;
  readonly sleep: (ms: number) => Promise<void>;
}

export const PATIENCE: Patience = { tries: 4, delayMs: 20_000, sleep: (ms) => new Promise((done) => setTimeout(done, ms)) };

/**
 * `siteRelease`, tried again while the only problem is that the latest release isn't `expect` yet;
 * any other failure (a bad signature, a missing file, GitHub unreachable) is returned at once.
 */
export async function siteReleaseWhenLatest(repo: string, sources: Sources, expect: string | undefined, patience: Patience = PATIENCE): Promise<Outcome<SiteRelease | typeof NO_RELEASE>> {
  for (let attempt = 1; ; attempt += 1) {
    const result = await siteRelease(repo, sources, expect);
    if (result.ok || result.notYet !== true || expect === undefined || attempt >= patience.tries) return result;
    console.error(`site: ${result.error} Trying again (${attempt + 1} of ${patience.tries}).`);
    await patience.sleep(patience.delayMs);
  }
}

/** At most this much of an asset is read: the feed and its signature are a few kilobytes. */
const MAX_ASSET = 1024 * 1024;
const TIMEOUT_MS = 30_000;

/** The update keys from their variables' values: the bare `RW…` line or the whole .pub file. */
export function publicKeys(values: readonly (string | undefined)[]): string[] {
  return values.flatMap((value) => {
    const line = (value ?? "").trim().split("\n").at(-1)?.trim() ?? "";
    return line === "" ? [] : [line];
  });
}

/** What this reads of GitHub's answers (the REST API's release objects). */
const GithubAsset = Schema.Struct({
  name: Schema.String,
  size: Schema.Number,
  digest: Schema.optional(Schema.NullOr(Schema.String)),
  browser_download_url: Schema.String,
  state: Schema.optional(Schema.String),
});
const GithubReleaseJson = Schema.Struct({ tag_name: Schema.String, assets: Schema.Array(GithubAsset) });
const GithubReleaseList = Schema.Array(Schema.Struct({ tag_name: Schema.String, draft: Schema.Boolean, prerelease: Schema.Boolean }));

/** The real sources' settings: GitHub's REST API at `api`, and the update keys' `RW…` lines. */
export interface GithubOptions {
  readonly api: string;
  readonly repo: string;
  readonly token: string | undefined;
  readonly keys: readonly string[];
}

/** The real sources: GitHub's REST API and the `minisign` on PATH. */
export function github(options: GithubOptions): Sources {
  const headers = new Headers({ accept: "application/vnd.github+json", "x-github-api-version": "2022-11-28" });
  if (options.token !== undefined && options.token !== "") headers.set("authorization", `Bearer ${options.token}`);
  const get = async (path: string): Promise<Outcome<Response>> => {
    const url = `${options.api}/repos/${options.repo}${path}`;
    try {
      return ok(await fetch(url, { headers, signal: AbortSignal.timeout(TIMEOUT_MS) }));
    } catch (error) {
      return failed(`GitHub can't be reached (${url}: ${String(error)}).`);
    }
  };
  const decode = async <A, I>(schema: Schema.Codec<A, I>, response: Response, what: string): Promise<Outcome<A>> => {
    try {
      return ok(Schema.decodeUnknownSync(schema)(JSON.parse(await response.text())));
    } catch (error) {
      return failed(`GitHub's answer for ${what} isn't what this reads (${String(error)}).`);
    }
  };

  return {
    latest: async () => {
      const response = await get("/releases/latest");
      if (!response.ok) return response;
      if (response.value.status === 404) {
        // No latest release; make sure GitHub lists no published one either before saying "none".
        const list = await get("/releases?per_page=100");
        if (!list.ok) return list;
        if (list.value.status !== 200) return failed(`GitHub answered ${list.value.status} listing ${options.repo}'s releases.`);
        const releases = await decode(GithubReleaseList, list.value, "the releases");
        if (!releases.ok) return releases;
        const published = releases.value.find((r) => !r.draft && !r.prerelease);
        // GitHub catching up after a release's first publish; worth waiting for when one is expected.
        if (published !== undefined) return notYet(`GitHub reports no latest release yet but lists ${published.tag_name} as published; run this again in a minute.`);
        return ok(null);
      }
      if (response.value.status !== 200) return failed(`GitHub answered ${response.value.status} for ${options.repo}'s latest release.`);
      const release = await decode(GithubReleaseJson, response.value, "the latest release");
      if (!release.ok) return release;
      const assets = release.value.assets
        .filter((a) => a.state === undefined || a.state === "uploaded")
        .map((a) => ({ name: a.name, size: a.size, digest: a.digest ?? null, url: a.browser_download_url }));
      return ok({ tag: release.value.tag_name, assets });
    },
    download: async (asset) => {
      const tooLarge = failed<Uint8Array>(`${asset.name} is larger than ${MAX_ASSET} bytes; it isn't a feed or its signature.`);
      if (asset.size > MAX_ASSET) return tooLarge;
      try {
        const response = await fetch(asset.url, { signal: AbortSignal.timeout(TIMEOUT_MS) });
        if (response.status !== 200) {
          await response.body?.cancel();
          return failed(`downloading ${asset.name} (${asset.url}) answered ${response.status}.`);
        }
        if (Number(response.headers.get("content-length") ?? "0") > MAX_ASSET || response.body === null) {
          await response.body?.cancel();
          return response.body === null ? failed(`downloading ${asset.name} (${asset.url}) gave no body.`) : tooLarge;
        }
        // Read with a cap, so a wrong large file is never held whole.
        const reader = response.body.getReader();
        const chunks: Uint8Array[] = [];
        let length = 0;
        for (let read = await reader.read(); !read.done; read = await reader.read()) {
          length += read.value.length;
          if (length > MAX_ASSET) {
            await reader.cancel();
            return tooLarge;
          }
          chunks.push(read.value);
        }
        return ok(Buffer.concat(chunks));
      } catch (error) {
        return failed(`${asset.name} can't be downloaded (${asset.url}: ${String(error)}).`);
      }
    },
    verify: async (feed, signature) => verifyWithMinisign(feed, signature, options.keys),
  };
}

/** Whether a .minisig is in minisign's legacy mode: its signature line starts with the algorithm `Ed` (prehashed is `ED`). */
export function isLegacySignature(signature: Uint8Array): boolean {
  const line = new TextDecoder().decode(signature).split("\n")[1]?.trim() ?? "";
  return Buffer.from(line, "base64").subarray(0, 2).toString("latin1") === "Ed";
}

/**
 * minisign's check of the feed's signature with each key in turn; the first that accepts it wins.
 * Prehashed signatures only (`-H`), as the app accepts.
 */
export function verifyWithMinisign(feed: Uint8Array, signature: Uint8Array, keys: readonly string[]): Outcome<void> {
  if (keys.length === 0) return failed("no update key to check it with: GHOST_TV_UPDATE_PUBKEY (and GHOST_TV_UPDATE_PUBKEY_SPARE) aren't set.");
  if (isLegacySignature(signature)) {
    return failed("it's signed in minisign's legacy mode (-l), which the app refuses. Sign it with minisign's default (prehashed) mode, as the release workflow does.");
  }
  const dir = mkdtempSync(join(tmpdir(), "site-feed-"));
  try {
    writeFileSync(join(dir, "stable.json"), feed);
    writeFileSync(join(dir, "stable.json.minisig"), signature);
    for (const key of keys) {
      const run = spawnSync("minisign", ["-V", "-H", "-q", "-P", key, "-m", join(dir, "stable.json"), "-x", join(dir, "stable.json.minisig")], { encoding: "utf8" });
      if (run.error !== undefined) return failed(`minisign can't be run (${run.error.message}); install it.`);
      if (run.status === 0) return ok(undefined);
    }
    return failed("its signature doesn't verify with GHOST_TV_UPDATE_PUBKEY or GHOST_TV_UPDATE_PUBKEY_SPARE, the keys built into the app.");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

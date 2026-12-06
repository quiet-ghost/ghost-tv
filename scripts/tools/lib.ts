/**
 * The tools list's shape and the Tools workflow's pure steps: picking upstream assets, reading
 * yt-dlp's checksums, the list's sequence, the app's rules for a list, and whether a new list is
 * needed. The app reads the list in crates/ghost-update/src/tools/list.rs; docs/releasing.md,
 * "The tools list".
 */
import { Schema } from "effect";

/** The list's fixed values, as the app checks them. */
export const LIST = { schema: 1, app: "ghost-tv", kind: "tools" } as const;

export const TARGETS = ["linux-x86_64", "windows-x86_64"] as const;
export type TargetName = (typeof TARGETS)[number];

/** The app's limits (crates/ghost-update/src/tools/{list,unpack}.rs). */
export const MAX_TOOL_BYTES = 512 * 1024 * 1024;
export const MAX_UNPACKED_BYTES = 1024 * 1024 * 1024;
export const MAX_ENTRIES = 20_000;
/** Seconds since 1970 reach it in about 3,100 years; milliseconds passed it in 1973. */
export const MAX_SEQUENCE = 100_000_000_000;

/** Where each tool's files come from, as the app allows (`allowed_prefix`). */
export const YTDLP_RELEASES = "https://github.com/yt-dlp/yt-dlp/releases/download/";
export const TOOLS_RELEASE = "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/";

export const Artifact = Schema.Struct({
  url: Schema.String,
  size: Schema.Number,
  sha256: Schema.String,
  exe: Schema.String,
  /** Ours: the upstream file's digest, when the artifact is our repack of it. */
  upstream_sha256: Schema.optional(Schema.String),
});
export type Artifact = typeof Artifact.Type;

export const Entry = Schema.Struct({
  version: Schema.String,
  rollback: Schema.Boolean,
  /** The upstream release it came from (informational). */
  source: Schema.String,
  targets: Schema.Record(Schema.String, Artifact),
});
export type Entry = typeof Entry.Type;

export const ToolsList = Schema.Struct({
  schema: Schema.Literal(LIST.schema),
  app: Schema.Literal(LIST.app),
  kind: Schema.Literal(LIST.kind),
  sequence: Schema.Number,
  published: Schema.String,
  tools: Schema.Record(Schema.String, Entry),
});
export type ToolsList = typeof ToolsList.Type;

export const Config = Schema.Struct({
  ytdlp: Schema.Struct({ repo: Schema.String, fingerprint: Schema.String }),
  streamlink: Schema.Struct({ linux_repo: Schema.String, windows_repo: Schema.String }),
  /** Upstream tags to hold a tool at (a rollback) instead of its latest release. */
  hold: Schema.Struct({ "yt-dlp": Schema.optional(Schema.String), streamlink: Schema.optional(Schema.String) }),
  /** A release younger than this many hours isn't listed yet; the version listed now stays. */
  min_age_hours: Schema.Struct({ "yt-dlp": Schema.Number, streamlink: Schema.Number }),
  /** An inconclusive smoke test fails the run once a release has waited this long unlisted. */
  stall_hours: Schema.Number,
  smoke: Schema.Struct({ videos: Schema.Array(Schema.String), channels: Schema.Array(Schema.String) }),
});
export type Config = typeof Config.Type;

/** A list, including the app's sequence bound (a list past it is refused there too). */
export function decodeList(text: string): ToolsList {
  const list = Schema.decodeUnknownSync(ToolsList)(JSON.parse(text));
  if (!Number.isSafeInteger(list.sequence) || list.sequence < 0 || list.sequence > MAX_SEQUENCE) {
    throw new Error(`sequence ${list.sequence} is outside 0 to ${MAX_SEQUENCE}`);
  }
  return list;
}

export function decodeConfig(text: string): Config {
  return Schema.decodeUnknownSync(Config)(JSON.parse(text));
}

/** `SHA2-256SUMS`: `<hex>  <name>` per line. */
export function parseSums(text: string): Map<string, string> {
  const sums = new Map<string, string>();
  for (const line of text.split("\n")) {
    const match = /^([0-9a-f]{64}) [ *]?(\S+)$/.exec(line.trim());
    if (match?.[1] !== undefined && match[2] !== undefined) sums.set(match[2], match[1]);
  }
  return sums;
}

/** yt-dlp's onedir zips, the program inside each. */
export const YTDLP_ASSETS: ReadonlyArray<readonly [TargetName, string, string]> = [
  ["linux-x86_64", "yt-dlp_linux.zip", "yt-dlp_linux"],
  ["windows-x86_64", "yt-dlp_win.zip", "yt-dlp.exe"],
];

/** Streamlink's official builds without FFmpeg: the x86_64 AppImage and the portable zip. */
export function streamlinkAsset(target: TargetName, version: string, names: readonly string[]): string | undefined {
  const v = version.replaceAll(".", "\\.");
  const pattern = target === "linux-x86_64" ? new RegExp(`^streamlink-${v}-cp\\d+-cp\\d+-manylinux_[0-9_]+_x86_64\\.AppImage$`) : new RegExp(`^streamlink-${v}-py\\d+-x86_64\\.zip$`);
  const found = names.filter((n) => pattern.test(n));
  return found.length === 1 ? found[0] : undefined;
}

/** Our repack's asset name, with the start of its SHA-256: a new repack never replaces a file a
 * published list names. */
export function repackName(target: TargetName, version: string, sha256: string): string {
  return `streamlink-${version}-${target}-${sha256.slice(0, 12)}.zip`;
}

/** The programs inside Streamlink's repacks. */
export const STREAMLINK_EXE = { "linux-x86_64": "AppRun", "windows-x86_64": "bin/streamlink.exe" } satisfies Readonly<Record<TargetName, string>>;

/** Only goes up: the publishing time, and past the last published list's. */
export function nextSequence(nowSeconds: number, previous: ToolsList | null): number {
  return Math.max(Math.floor(nowSeconds), (previous?.sequence ?? 0) + 1);
}

/** What a list offers installs: each tool's version, rollback, platforms and upstream files. */
function offer(list: ToolsList): string {
  return JSON.stringify(
    Object.entries(list.tools)
      .toSorted(([a], [b]) => a.localeCompare(b))
      .map(([name, e]) => [name, e.version, e.rollback, Object.keys(e.targets).toSorted(), Object.values(e.targets).map((t) => t.upstream_sha256 ?? t.sha256)]),
  );
}

/** Whether `next` offers anything the published list doesn't (a version, a rollback, a platform,
 * another upstream file). */
export function changed(previous: ToolsList | null, next: ToolsList): boolean {
  return previous === null || offer(previous) !== offer(next);
}

/** The new list, entirely from what this run verified; the previous (verified) list only sets
 * the lowest sequence. */
export function buildList(previous: ToolsList | null, tools: Readonly<Record<string, Entry>>, nowSeconds: number): ToolsList {
  return { ...LIST, sequence: nextSequence(nowSeconds, previous), published: new Date(nowSeconds * 1000).toISOString().replace(/\.\d{3}Z$/, "Z"), tools };
}

/** A tool version as the app reads it: numbers separated by `.` or `-`. */
export function validVersion(version: string): boolean {
  return /^\d+([.-]\d+)*$/.test(version) && version.length <= 64;
}

/** `url` is a file directly under the tool's prefix, plain path segments only (the app's rule). */
export function allowedUrl(tool: string, url: string): boolean {
  const prefix = tool === "yt-dlp" ? YTDLP_RELEASES : TOOLS_RELEASE;
  if (!url.startsWith(prefix)) return false;
  const segments = url.slice(prefix.length).split("/");
  const depth = tool === "yt-dlp" ? 2 : 1;
  return segments.length === depth && segments.every((s) => s !== "" && s !== "." && s !== ".." && s.length <= 255 && /^[A-Za-z0-9._+-]+$/.test(s));
}

function safeRelative(path: string): boolean {
  return path !== "" && path.length <= 1024 && path.split("/").every((p) => p !== "" && p !== "." && p !== ".." && p.length <= 255 && ![...p].some((ch) => ch === "\\" || ch === ":" || ch.charCodeAt(0) < 0x20));
}

/** What the app would refuse in `list`; empty when it would take it. */
export function problems(list: ToolsList): string[] {
  const found: string[] = [];
  if (!Number.isSafeInteger(list.sequence) || list.sequence < 0 || list.sequence > MAX_SEQUENCE) found.push(`sequence ${list.sequence} is outside 0 to ${MAX_SEQUENCE}`);
  for (const [tool, entry] of Object.entries(list.tools)) {
    if (!validVersion(entry.version)) found.push(`${tool}: version ${entry.version} isn't one the app reads`);
    for (const [target, a] of Object.entries(entry.targets)) {
      const at = `${tool} ${target}`;
      if (!allowedUrl(tool, a.url)) found.push(`${at}: ${a.url} isn't under the tool's prefix`);
      if (!Number.isSafeInteger(a.size) || a.size < 1 || a.size > MAX_TOOL_BYTES) found.push(`${at}: size ${a.size} is outside 1 byte to 512 MiB`);
      if (!/^[0-9a-f]{64}$/.test(a.sha256)) found.push(`${at}: sha256 isn't 64 lowercase hex digits`);
      if (!safeRelative(a.exe) || (target.startsWith("windows-") && !a.exe.endsWith(".exe"))) found.push(`${at}: exe ${a.exe} isn't a program inside the zip`);
    }
  }
  return found;
}

/** What unpacking `entries` (`unzip -l`'s files and total size) would refuse in the app. */
export function archiveProblems(name: string, entries: number, unpackedBytes: number): string[] {
  const found: string[] = [];
  if (entries > MAX_ENTRIES) found.push(`${name} has ${entries} entries, more than ${MAX_ENTRIES}`);
  if (unpackedBytes > MAX_UNPACKED_BYTES) found.push(`${name} unpacks to ${unpackedBytes} bytes, more than 1 GiB`);
  return found;
}
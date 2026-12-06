/**
 * The tools list's shape and the Tools workflow's pure steps: picking upstream assets, reading
 * yt-dlp's checksums, the list's sequence, and whether a new list is needed. The app reads the
 * list in crates/ghost-update/src/tools/list.rs; docs/releasing.md, "The tools list".
 */
import { Schema } from "effect";

/** The list's fixed values, as the app checks them. */
export const LIST = { schema: 1, app: "ghost-tv", kind: "tools" } as const;

export const TARGETS = ["linux-x86_64", "windows-x86_64"] as const;
export type TargetName = (typeof TARGETS)[number];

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
  smoke: Schema.Struct({ videos: Schema.Array(Schema.String), channels: Schema.Array(Schema.String) }),
});
export type Config = typeof Config.Type;

export function decodeList(text: string): ToolsList {
  return Schema.decodeUnknownSync(ToolsList)(JSON.parse(text));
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

/** Our repack's file name, an asset of the `tools` release. */
export function repackName(target: TargetName, version: string): string {
  return `streamlink-${version}-${target}.zip`;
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

/** Whether `next` offers anything the published list doesn't (a version, a rollback, a platform). */
export function changed(previous: ToolsList | null, next: ToolsList): boolean {
  return previous === null || offer(previous) !== offer(next);
}

/** The new list; a tool whose version didn't change keeps its published artifacts, so a repack
 * that isn't byte-for-byte the same doesn't move installs. */
export function buildList(previous: ToolsList | null, tools: Readonly<Record<string, Entry>>, nowSeconds: number): ToolsList {
  const kept: Record<string, Entry> = {};
  for (const [name, entry] of Object.entries(tools)) {
    const before = previous?.tools[name];
    const same = before !== undefined && before.version === entry.version && before.rollback === entry.rollback;
    kept[name] = same ? before : entry;
  }
  return { ...LIST, sequence: nextSequence(nowSeconds, previous), published: new Date(nowSeconds * 1000).toISOString().replace(/\.\d{3}Z$/, "Z"), tools: kept };
}

/** A tool version as the app reads it: numbers separated by `.` or `-`. */
export function validVersion(version: string): boolean {
  return /^\d+([.-]\d+)*$/.test(version) && version.length <= 64;
}
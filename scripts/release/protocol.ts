/**
 * The stable feed's fixed values, as the updater checks them; feed.ts writes them, site.ts reads
 * them. A dev build's feed differs only in its `channel`.
 */
export const FEED = { schema: 1, app: "ghost-tv", channel: "stable" } as const;

/** One target per platform the release ships, `<os>-<arch>` as Rust names them. */
export const TARGETS: readonly string[] = ["linux-x86_64", "windows-x86_64"];

/** A file attached to the release: where it is, its exact length and SHA-256 (lowercase hex). */
export interface File {
  readonly url: string;
  readonly size: number;
  readonly sha256: string;
}

export interface Target extends File {
  readonly rollout_percent: number;
  readonly required: boolean;
  /**
   * What people download for this platform when it isn't the updater's file (on Windows the
   * setup). The updater ignores it; it's in the feed so the site's download is signed too.
   */
  readonly download?: File;
}

/** Targets whose people download something else than the updater does: Windows offers its setup. */
export const NEEDS_DOWNLOAD: readonly string[] = ["windows-x86_64"];

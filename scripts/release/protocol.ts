/** The update feed's fixed values, as the updater checks them; feed.ts writes them, site.ts reads them. */
export const FEED = { schema: 1, app: "ghost-tv", channel: "stable" } as const;

/** One target per platform the release ships, `<os>-<arch>` as Rust names them. */
export const TARGETS: readonly string[] = ["linux-x86_64", "windows-x86_64"];

export interface Target {
  readonly url: string;
  readonly size: number;
  readonly sha256: string;
  readonly rollout_percent: number;
  readonly required: boolean;
}

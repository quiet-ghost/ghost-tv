import { join, posix, win32 } from "node:path";
import { fileURLToPath } from "node:url";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

/** Directory name for per-user private state; the application name, ghost-stream. */
const dataDirectoryName = "ghost-stream";

/** Where a running service reads bundled resources and keeps private state; every path is absolute. */
export type ServiceLayout = {
  /** Drizzle migration folder containing `meta/_journal.json`. */
  readonly migrations: string;
  readonly overlayAssets: string;
  /** Saved OBS overlay settings; a missing file leaves the overlay disabled unless the environment enables it. */
  readonly overlaySettingsFile: string;
  /** Used only when `DB_PATH` is not set explicitly. */
  readonly defaultDatabase: string;
};

/** Folder that `scripts/build/compile-service.ts` stages and embeds with `--asset`. */
export const serviceResourcesDirectory = "service-resources";

function privateState(state: string) {
  return {
    overlaySettingsFile: join(state, "hunt-overlay.env"),
    defaultDatabase: join(state, "ledger.sqlite"),
  };
}

export const ServiceLayout = {
  /** `bun run start`, development and maintenance scripts: workspace build outputs and the workspace's `data/`. */
  checkout(): ServiceLayout {
    const workspace = fileURLToPath(new URL("../../..", import.meta.url));
    return {
      migrations: join(workspace, "host-service", "migrations"),
      overlayAssets: join(workspace, "overlay", "dist"),
      ...privateState(join(workspace, "data")),
    };
  },
  /**
   * The compiled service: the staged resources folder is embedded under the bundle root (`import.meta.dir` of the
   * compiled entry); private state lives in the per-user data directory, never the working directory.
   */
  compiled(bundleRoot: string, dataDirectory: string): ServiceLayout {
    const resources = join(bundleRoot, serviceResourcesDirectory);
    return {
      migrations: join(resources, "migrations"),
      overlayAssets: join(resources, "overlay"),
      ...privateState(dataDirectory),
    };
  },
  /** Per-user, machine-local application data (XDG on Linux, %LOCALAPPDATA% on Windows). */
  dataDirectory(
    platform: NodeJS.Platform,
    environment: Readonly<NodeJS.ProcessEnv>,
    home: string,
  ): LedgerResult<string> {
    if (platform === "win32") {
      const local = environment["LOCALAPPDATA"];
      if (!local || !win32.isAbsolute(local))
        return LedgerResult.error(
          "storage_unavailable",
          "Could not find the Windows local application data folder (%LOCALAPPDATA%). Sign in to a normal Windows user session and start the service again; no data was written.",
        );
      return LedgerResult.ok(win32.join(local, dataDirectoryName));
    }
    // The XDG specification ignores relative values.
    const xdg = environment["XDG_DATA_HOME"];
    if (platform !== "darwin" && xdg && posix.isAbsolute(xdg))
      return LedgerResult.ok(posix.join(xdg, dataDirectoryName));
    if (!home || !posix.isAbsolute(home))
      return LedgerResult.error(
        "storage_unavailable",
        "Could not find the home directory for application data. Set HOME (or XDG_DATA_HOME on Linux) and start the service again; no data was written.",
      );
    if (platform === "darwin")
      return LedgerResult.ok(posix.join(home, "Library", "Application Support", dataDirectoryName));
    return LedgerResult.ok(posix.join(home, ".local", "share", dataDirectoryName));
  },
} as const;

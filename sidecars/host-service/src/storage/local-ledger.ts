import { Database } from "bun:sqlite";
import { mkdirSync, statfsSync } from "node:fs";
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { drizzle } from "drizzle-orm/bun-sqlite";
import { migrate } from "drizzle-orm/bun-sqlite/migrator";
import { readMigrationFiles } from "drizzle-orm/migrator";
import { z } from "zod";
import type { LedgerStore } from "@ghost-stream/domain/ledger/ledger-store.ts";
import { createLocalWallet } from "./wallet/local-wallet";
import { createLocalBonusHunts } from "./hunts/local-bonus-hunts";
import { createLocalGameCatalog } from "./catalog/local-game-catalog";
import { createLocalHuntOverlays } from "./overlays/local-hunt-overlays";
import { createLocalReportRows } from "./ledger/local-report-rows";
import { createLocalTwitchAuth } from "./twitch/auth/local-twitch-auth";
import { createLocalGameCallPools } from "./twitch/calls/local-game-call-pools";
import { createLocalBets } from "./ledger/local-bets";
import { createLocalFx } from "./fx/local-fx";
import { createLocalGiveaways } from "./twitch/giveaways/local-giveaways";
import { createLocalChatWorkspace } from "./twitch/chat/local-chat-workspace";
import { createLocalChatLogs } from "./twitch/chat/local-chat-logs";
import type { ChatLogDisk } from "./twitch/chat/local-chat-logs";
import { createLocalHostOwner } from "./host/local-host-owner";
import { createLocalHostWorkspaces } from "./host/local-host-workspaces";
import { createLocalHostRemote } from "./host/local-host-remote";
import { createLocalHostPreferences } from "./host/local-host-preferences";
import { createLocalObsConnection } from "./obs/local-obs-connection";
import { createLocalHostPairing } from "./host/local-host-pairing";
import { createLocalHostMembers } from "./host/local-host-members";
/**
 * ghost-stream starts from one squashed baseline and never upgrades older ledgers (specs/standalone-host.md: history
 * starts fresh). A database that recorded migrations this build does not know is refused before anything is written.
 */
function refusePreBaselineDatabase(sqlite: Database, migrationsFolder: string, filename: string) {
  const tracked = sqlite
    .query("SELECT name FROM sqlite_master WHERE type = 'table' AND name = '__drizzle_migrations'")
    .get();
  if (tracked === null) return;
  const known = new Set(
    readMigrationFiles({ migrationsFolder }).map((migration) => migration.hash),
  );
  const applied = z
    .array(z.object({ hash: z.string() }))
    .parse(sqlite.query("SELECT hash FROM __drizzle_migrations").all());
  if (applied.every((migration) => known.has(migration.hash))) return;
  sqlite.close();
  throw new Error(
    `${filename} was created before the ghost-stream baseline and cannot be opened by this version. Use a new database file (history starts fresh; re-import current CSVs). The existing file was not modified.`,
  );
}

/** Free bytes on the volume holding `folder` (`statfs`), or null when it cannot be measured. */
function volumeFree(folder: string): ChatLogDisk {
  return () => {
    try {
      const volume = statfsSync(folder);
      return Number(volume.bavail) * Number(volume.bsize);
    } catch (error) {
      console.warn("chat_log_disk_unmeasured", {
        cause: error instanceof Error ? error.name : "unknown",
      });
      return null;
    }
  };
}

/**
 * Opens the local SQLite adapter; native APIs never escape this composition boundary. `migrations` defaults to
 * the repository folder; the compiled service passes its embedded copy. Saved chat logs measure the database's
 * volume for their "until the disk is nearly full" limit (`disk` replaces that in tests; in memory it is unknown).
 */
export function createLocalLedger(
  filename: string,
  options: { readonly migrations?: string; readonly disk?: ChatLogDisk } = {},
) {
  if (filename !== ":memory:") mkdirSync(dirname(filename), { recursive: true });
  const sqlite = new Database(filename, { create: true, strict: true });
  const migrationsFolder =
    options.migrations ?? fileURLToPath(new URL("../../migrations", import.meta.url));
  refusePreBaselineDatabase(sqlite, migrationsFolder, filename);
  sqlite.exec("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;");
  const db = drizzle(sqlite);
  migrate(db, { migrationsFolder });

  const reportRows = createLocalReportRows(sqlite);
  const ledger: LedgerStore = {
    ...createLocalBets(sqlite, reportRows),
    wallet: createLocalWallet(sqlite),
    hunts: createLocalBonusHunts(sqlite, reportRows.all),
    catalog: createLocalGameCatalog(sqlite),
    overlays: createLocalHuntOverlays(sqlite),
  };
  const chatWorkspace = createLocalChatWorkspace(sqlite);
  const hostMembers = createLocalHostMembers(sqlite);
  return {
    ledger,
    fx: createLocalFx(sqlite),
    twitch: createLocalTwitchAuth(sqlite),
    hostOwner: createLocalHostOwner(sqlite),
    hostMembers,
    hostPairing: createLocalHostPairing(sqlite, hostMembers),
    hostRemote: createLocalHostRemote(sqlite),
    hostPreferences: createLocalHostPreferences(sqlite),
    hostWorkspaces: createLocalHostWorkspaces(sqlite),
    obsConnection: createLocalObsConnection(sqlite),
    calls: createLocalGameCallPools(sqlite),
    giveaways: createLocalGiveaways(sqlite),
    chatWorkspace,
    chatLogs: createLocalChatLogs(
      sqlite,
      chatWorkspace,
      options.disk ?? (filename === ":memory:" ? () => null : volumeFree(dirname(filename))),
    ),
    close: () => sqlite.close(),
  };
}

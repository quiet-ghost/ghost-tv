import type { Database } from "bun:sqlite";
import { z } from "zod";
import { hostRemoteSettingsSchema } from "@ghost-stream/domain/host/host-remote.ts";
import type { HostRemoteSettings, HostRemoteStore } from "@ghost-stream/domain/host/host-remote.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedRemote = z.object({ payload: z.string() });
const initial: HostRemoteSettings = { consented: false, enabled: false, route: null };

function remoteStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("host_remote_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access the hosting settings. Check the database and retry; hosting was not changed.",
    );
  }
}

/** The single hosting-settings row; absent means never hosted. */
export function createLocalHostRemote(sqlite: Database): HostRemoteStore {
  return {
    read: () =>
      remoteStorage(() => {
        const row = sqlite.query("SELECT payload FROM host_remote WHERE slot = 1").get();
        return LedgerResult.ok(
          row === null
            ? initial
            : hostRemoteSettingsSchema.parse(JSON.parse(storedRemote.parse(row).payload)),
        );
      }),
    write: (settings) =>
      remoteStorage(() => {
        sqlite
          .query(
            "INSERT INTO host_remote (slot, payload) VALUES (1, ?) ON CONFLICT(slot) DO UPDATE SET payload = excluded.payload",
          )
          .run(JSON.stringify(hostRemoteSettingsSchema.parse(settings)));
        return LedgerResult.ok(undefined);
      }),
  };
}

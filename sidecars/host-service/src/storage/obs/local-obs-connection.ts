import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  ObsConnection,
  obsStoredConnectionSchema,
} from "@ghost-stream/domain/obs/obs-connection.ts";
import type { ObsConnectionStore } from "@ghost-stream/domain/obs/obs-connection.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedRow = z.object({ payload: z.string() });

function obsStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("obs_connection_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access the OBS connection settings. Check the database and retry; the OBS connection was not changed.",
    );
  }
}

/** The single OBS connection row; absent means never configured (off, default address). */
export function createLocalObsConnection(sqlite: Database): ObsConnectionStore {
  return {
    read: () =>
      obsStorage(() => {
        const row = sqlite.query("SELECT payload FROM obs_connection WHERE slot = 1").get();
        return LedgerResult.ok(
          row === null
            ? ObsConnection.initial
            : obsStoredConnectionSchema.parse(JSON.parse(storedRow.parse(row).payload)),
        );
      }),
    write: (connection) =>
      obsStorage(() => {
        sqlite
          .query(
            "INSERT INTO obs_connection (slot, payload) VALUES (1, ?) ON CONFLICT(slot) DO UPDATE SET payload = excluded.payload",
          )
          .run(JSON.stringify(obsStoredConnectionSchema.parse(connection)));
        return LedgerResult.ok(undefined);
      }),
  };
}

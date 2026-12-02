import type { Database } from "bun:sqlite";
import { z } from "zod";
import { LedgerCache } from "@ghost-stream/domain/ledger-cache.ts";

const versionSchema = z.object({ data_version: z.number().int() });

/** SQLite data_version catches other connections' commits; local writers explicitly invalidate. */
export function createLocalReadCache<T>(
  sqlite: Database,
  maxEntries: number,
  maxWeight: number,
  weigh: (value: T) => number,
): LedgerCache<T> {
  const cache = LedgerCache.create(maxEntries, maxWeight, weigh);
  const statement = sqlite.query("PRAGMA data_version");
  let version = versionSchema.parse(statement.get()).data_version;
  return {
    ...cache,
    get(key) {
      const current = versionSchema.parse(statement.get()).data_version;
      if (current !== version) {
        cache.clear();
        version = current;
      }
      return cache.get(key);
    },
  };
}

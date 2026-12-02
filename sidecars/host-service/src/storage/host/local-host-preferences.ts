import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  HostPreferences,
  hostPreferencesSchema,
  storedHostPreferencesSchema,
} from "@ghost-stream/domain/host/host-preferences.ts";
import type { HostPreferencesStore } from "@ghost-stream/domain/host/host-preferences.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedPreferences = z.object({ revision: z.number(), payload: z.string() });

function preferencesStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("host_preferences_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access this install's preferences. Check the database and retry; no preference was changed.",
    );
  }
}

/**
 * The single preferences row; absent means never saved, which reads as every optional tool on, Home's default layout
 * and quick actions. A row saved before Home could be arranged reads with the default layout; one with the earlier
 * single `homeLayout` reads as one layout named "Default".
 */
export function createLocalHostPreferences(sqlite: Database): HostPreferencesStore {
  const read = () => {
    const row = sqlite.query("SELECT revision, payload FROM host_preferences WHERE slot = 1").get();
    if (row === null) return HostPreferences.initial;
    const stored = storedPreferences.parse(row);
    const preferences = HostPreferences.fromStored(
      storedHostPreferencesSchema.parse(JSON.parse(stored.payload)),
    );
    if (preferences.revision !== stored.revision)
      throw new Error("Preference columns disagree with payload");
    return preferences;
  };
  return {
    read: () => preferencesStorage(() => LedgerResult.ok(read())),
    write: (update) =>
      preferencesStorage(() =>
        sqlite.transaction(() => {
          const current = read();
          if (current.revision !== update.expectedRevision)
            return LedgerResult.error<never>(
              "owner_conflict",
              "This install's preferences changed meanwhile. Reload them and retry; nothing was changed.",
            );
          const next = hostPreferencesSchema.parse({
            revision: current.revision + 1,
            enabledTools: HostPreferences.normalize(update.enabledTools ?? current.enabledTools),
            homeLayouts: update.homeLayouts
              ? HostPreferences.layouts(update.homeLayouts)
              : current.homeLayouts,
            quickActions: update.quickActions ?? current.quickActions,
            recentEmotes: update.recentEmotes ?? current.recentEmotes,
          });
          sqlite
            .query(
              "INSERT INTO host_preferences (slot, revision, payload) VALUES (1, ?, ?) ON CONFLICT(slot) DO UPDATE SET revision = excluded.revision, payload = excluded.payload",
            )
            .run(next.revision, JSON.stringify(HostPreferences.toStored(next)));
          return LedgerResult.ok(next);
        })(),
      ),
  };
}

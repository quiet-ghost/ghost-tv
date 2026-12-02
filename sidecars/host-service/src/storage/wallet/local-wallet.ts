import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  WalletLedger,
  walletWorkspaceSchema,
  walletRecordSchema,
  walletSettingsSchema,
  walletSummarySchema,
  walletKindSchema,
} from "@ghost-stream/domain/wallet/wallet-ledger.ts";
import type { WalletStore } from "@ghost-stream/domain/wallet/wallet-ledger.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const jsonRow = z.object({ payload: z.string() });
async function run<T>(operation: () => LedgerResult<T>): Promise<LedgerResult<T>> {
  try {
    return operation();
  } catch (error) {
    console.error("wallet_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access the wallet ledger. No partial writes were committed; check database availability and retry.",
    );
  }
}
/** Migrated wallet tables keep canonical decimal JSON and an atomic revision audit. */
export function createLocalWallet(sqlite: Database): WalletStore {
  const imports = (owner: string) =>
    z
      .array(
        z.object({
          hash: z.string(),
          kind: walletKindSchema,
          filename: z.string(),
          imported_at: z.string(),
          payload: z.string(),
        }),
      )
      .parse(
        sqlite
          .query(
            "SELECT hash,kind,filename,imported_at,payload FROM wallet_imports WHERE owner_id = ? ORDER BY imported_at DESC",
          )
          .all(owner),
      )
      .map((row) => ({
        hash: row.hash,
        kind: row.kind,
        filename: row.filename,
        importedAt: row.imported_at,
        summary: walletSummarySchema.parse(JSON.parse(row.payload)),
      }));
  const records = (owner: string) =>
    z
      .array(jsonRow)
      .parse(
        sqlite
          .query("SELECT payload FROM wallet_transactions WHERE owner_id = ? ORDER BY id")
          .all(owner),
      )
      .map((row) => walletRecordSchema.parse(JSON.parse(row.payload)));
  return {
    imports(owner) {
      return run(() => {
        const rows = z
          .array(z.object({ kind: walletKindSchema, count: z.number().int().nonnegative() }))
          .parse(
            sqlite
              .query(
                "SELECT json_extract(payload, '$.kind') AS kind,count(*) AS count FROM wallet_transactions WHERE owner_id = ? GROUP BY kind",
              )
              .all(owner),
          );
        const counts = { deposit: 0, withdrawal: 0, reward: 0 };
        for (const row of rows) counts[row.kind] = row.count;
        return LedgerResult.ok({ imports: imports(owner), counts });
      });
    },
    workspace(owner) {
      return run(() => {
        const saved = sqlite
          .query("SELECT payload FROM wallet_settings WHERE owner_id = ?")
          .get(owner);
        return LedgerResult.ok(
          walletWorkspaceSchema.parse({
            records: records(owner),
            settings: saved
              ? walletSettingsSchema.parse(JSON.parse(jsonRow.parse(saved).payload))
              : WalletLedger.defaults(),
            imports: imports(owner),
          }),
        );
      });
    },
    merge(owner, incoming, metadata) {
      return run(() =>
        sqlite.transaction(() => {
          const plan = WalletLedger.plan(records(owner), incoming);
          if (!plan.ok || !metadata) return plan.ok ? LedgerResult.ok(plan.value.summary) : plan;
          for (const record of plan.value.writes) {
            const payload = JSON.stringify(record);
            sqlite
              .query(
                "INSERT INTO wallet_transactions VALUES (?, ?, ?) ON CONFLICT(owner_id,id) DO UPDATE SET payload=excluded.payload",
              )
              .run(owner, record.id, payload);
            sqlite
              .query("INSERT INTO wallet_revisions VALUES (?, ?, ?, ?)")
              .run(owner, record.id, metadata.importedAt, payload);
          }
          const kind = incoming[0]?.kind;
          if (kind)
            sqlite
              .query("INSERT OR IGNORE INTO wallet_imports VALUES (?, ?, ?, ?, ?, ?)")
              .run(
                owner,
                metadata.hash,
                kind,
                metadata.filename,
                metadata.importedAt,
                JSON.stringify(plan.value.summary),
              );
          return LedgerResult.ok(plan.value.summary);
        })(),
      );
    },
    settings(owner, settings) {
      return run(() => {
        sqlite
          .query(
            "INSERT INTO wallet_settings VALUES (?, ?) ON CONFLICT(owner_id) DO UPDATE SET payload=excluded.payload",
          )
          .run(owner, JSON.stringify(settings));
        return LedgerResult.ok(settings);
      });
    },
  };
}

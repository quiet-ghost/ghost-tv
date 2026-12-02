import type { Database } from "bun:sqlite";
import { sql } from "drizzle-orm";
import { drizzle } from "drizzle-orm/bun-sqlite";
import { z } from "zod";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import type { FxStore } from "@ghost-stream/domain/fx/fx-report.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { ledgerFxQuotes } from "../ledger-schema";
import { createLocalReadCache } from "../local-read-cache";
import { storageOperation } from "../local-storage-operation";
/** Quote writes invalidate the shared quote identity only after their transaction. */
export function createLocalFx(sqlite: Database): FxStore {
  const db = drizzle(sqlite);
  const quoteCache = createLocalReadCache<FxQuote[]>(sqlite, 1, 100_000, (rows) => rows.length + 1);
  const fx: FxStore = {
    readQuotes() {
      return storageOperation("read cached reference rates", () => {
        const cached = quoteCache.get("quotes");
        if (cached) return LedgerResult.ok(cached);
        const quotes = z.array(FxQuote.schema).parse(db.select().from(ledgerFxQuotes).all());
        quoteCache.set("quotes", quotes);
        return LedgerResult.ok(quotes);
      });
    },
    saveQuotes(quotes) {
      return storageOperation("save reference rates", () => {
        const saved = db.transaction(() => {
          for (let offset = 0; offset < quotes.length; offset += 250) {
            db.insert(ledgerFxQuotes)
              .values(quotes.slice(offset, offset + 250))
              .onConflictDoUpdate({
                target: [ledgerFxQuotes.provider, ledgerFxQuotes.date, ledgerFxQuotes.currency],
                set: { usdRate: sql`excluded.usd_rate`, fetchedAt: sql`excluded.fetched_at` },
              })
              .run();
          }
          return LedgerResult.ok(quotes.length);
        });
        quoteCache.clear();
        return saved;
      });
    },
  };
  return fx;
}

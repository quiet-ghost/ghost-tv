import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  BonusHunt,
  bonusHuntSchema,
  bonusEntrySchema,
  bonusGameSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { bonusHuntPageSize } from "@ghost-stream/domain/hunts/bonus-hunt-store.ts";
import type { BonusHuntStore } from "@ghost-stream/domain/hunts/bonus-hunt-store.ts";
import type { BonusGame } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { ReportBucket } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { LedgerCache } from "@ghost-stream/domain/ledger-cache.ts";
import { LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const payloadRow = z.object({ payload: z.string() });
const lower = (value: string) => value.replace(/[A-Z]/g, (letter) => letter.toLowerCase());
type PlayedGameIndex = {
  rows: readonly ReportBucket[];
  games: { game: BonusGame; titleSearch: string; providerSearch: string }[];
};
async function huntStorage<T>(operation: () => LedgerResult<T>): Promise<LedgerResult<T>> {
  try {
    return operation();
  } catch (error) {
    console.error("bonus_hunt_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access bonus hunts. No partial write was committed. Check database availability and retry.",
    );
  }
}
/** SQLite stores validated hunt aggregates; no database handles cross this boundary. */
export function createLocalBonusHunts(
  sqlite: Database,
  reportRows: (ownerId: string) => readonly ReportBucket[],
): BonusHuntStore {
  const played = LedgerCache.create<PlayedGameIndex>(8, 25_000, (index) => index.games.length + 1);
  const active = (owner: string, except: string) =>
    sqlite
      .query(
        "SELECT id FROM bonus_hunts WHERE owner_id = ? AND status IN ('collecting','opening') AND id != ?",
      )
      .get(owner, except);
  return {
    remove(owner, id, expectedRevision) {
      return huntStorage(() =>
        sqlite.transaction(() => {
          const deleted = sqlite
            .query("DELETE FROM bonus_hunts WHERE owner_id = ? AND id = ? AND revision = ?")
            .run(owner, id, expectedRevision);
          if (deleted.changes === 1) {
            sqlite
              .query(
                "UPDATE hunt_overlays SET target_hunt_id = NULL, revision = revision + 1 WHERE owner_id = ? AND target_hunt_id = ?",
              )
              .run(owner, id);
            return LedgerResult.ok(id);
          }
          const remaining = sqlite
            .query("SELECT id FROM bonus_hunts WHERE owner_id = ? AND id = ?")
            .get(owner, id);
          return remaining
            ? LedgerResult.error(
                "hunt_conflict",
                "This hunt changed before deletion. Cancel and reload it to review the latest results before deleting.",
              )
            : LedgerResult.error(
                "not_found",
                "This hunt has already been deleted or is unavailable for your profile. Return to hunt history.",
              );
        })(),
      );
    },
    playedGames(owner, query) {
      return huntStorage(() => {
        const rows = reportRows(owner);
        let index = played.get(owner);
        if (!index || index.rows !== rows) {
          const games = new Map<string, ReportBucket>();
          for (const row of rows) {
            const key = BonusHunt.gameKey(row.provider, row.game);
            const previous = games.get(key);
            if (!previous || row.lastAt > previous.lastAt) games.set(key, row);
          }
          index = {
            rows,
            games: [...games.values()]
              .toSorted((a, b) => b.lastAt.localeCompare(a.lastAt))
              .map((row) => ({
                game: bonusGameSchema.parse({
                  key: BonusHunt.gameKey(row.provider, row.game),
                  source: "imported",
                  title: row.game,
                  provider: row.provider,
                  imageUrl: null,
                }),
                titleSearch: lower(row.game),
                providerSearch: lower(row.provider),
              })),
          };
          played.set(owner, index);
        }
        const needle = query.toLowerCase();
        const matches: BonusGame[] = [];
        for (const item of index.games) {
          if (!item.titleSearch.includes(needle) && !item.providerSearch.includes(needle)) continue;
          matches.push(item.game);
          if (matches.length === 20) break;
        }
        return LedgerResult.ok(matches);
      });
    },
    pastBonuses(owner, gameKey, excludeHuntId) {
      return huntStorage(() => {
        const rows = z
          .array(payloadRow)
          .parse(
            sqlite
              .query(
                "SELECT entry.value AS payload FROM bonus_hunts AS hunt, json_each(hunt.payload, '$.entries') AS entry WHERE hunt.owner_id = ? AND hunt.status = 'completed' AND hunt.id != ? AND json_extract(entry.value, '$.game.key') = ?",
              )
              .all(owner, excludeHuntId, gameKey),
          );
        return LedgerResult.ok(rows.map((row) => bonusEntrySchema.parse(JSON.parse(row.payload))));
      });
    },
    create(owner, hunt) {
      return huntStorage(() =>
        sqlite.transaction(() => {
          if (LedgerProfile.ownerId(hunt.profileId) !== owner)
            return LedgerResult.error(
              "access_denied",
              "Hunt owner does not match the selected profile.",
            );
          if (active(owner, ""))
            return LedgerResult.error(
              "hunt_conflict",
              "An active hunt already exists. Finish or archive it before starting another.",
            );
          sqlite
            .query(
              "INSERT INTO bonus_hunts (owner_id,id,status,created_at,revision,payload) VALUES (?,?,?,?,?,?)",
            )
            .run(
              owner,
              hunt.id,
              hunt.phase.kind,
              hunt.createdAt,
              hunt.revision,
              JSON.stringify(bonusHuntSchema.parse(hunt)),
            );
          sqlite
            .query(
              "UPDATE hunt_overlays SET target_hunt_id = ?, revision = revision + 1 WHERE owner_id = ? AND target_hunt_id IS NOT ?",
            )
            .run(hunt.id, owner, hunt.id);
          return LedgerResult.ok(hunt);
        })(),
      );
    },
    read(owner, id) {
      return huntStorage(() => {
        const row = sqlite
          .query("SELECT payload FROM bonus_hunts WHERE owner_id = ? AND id = ?")
          .get(owner, id);
        return row
          ? LedgerResult.ok(bonusHuntSchema.parse(JSON.parse(payloadRow.parse(row).payload)))
          : LedgerResult.error(
              "not_found",
              "This hunt is unavailable for the selected profile. Return to hunt history.",
            );
      });
    },
    list(owner, page, historyOnly) {
      return huntStorage(() => {
        const condition = historyOnly ? "AND status IN ('completed','archived')" : "";
        const count = z
          .object({ total: z.number().int().nonnegative() })
          .parse(
            sqlite
              .query(`SELECT count(*) AS total FROM bonus_hunts WHERE owner_id = ? ${condition}`)
              .get(owner),
          );
        const currentPage = Math.min(page, Math.max(1, Math.ceil(count.total / bonusHuntPageSize)));
        const current = historyOnly
          ? null
          : sqlite
              .query(
                "SELECT payload FROM bonus_hunts WHERE owner_id = ? AND status IN ('collecting','opening') LIMIT 1",
              )
              .get(owner);
        const rows = z
          .array(payloadRow)
          .parse(
            sqlite
              .query(
                `SELECT payload FROM bonus_hunts WHERE owner_id = ? ${condition} ORDER BY CASE WHEN status IN ('collecting','opening') THEN 0 ELSE 1 END, created_at DESC, id DESC LIMIT ? OFFSET ?`,
              )
              .all(owner, bonusHuntPageSize, (currentPage - 1) * bonusHuntPageSize),
          );
        return LedgerResult.ok({
          items: rows.map((row) => bonusHuntSchema.parse(JSON.parse(row.payload))),
          active: current
            ? bonusHuntSchema.parse(JSON.parse(payloadRow.parse(current).payload))
            : null,
          total: count.total,
          page: currentPage,
        });
      });
    },
    save(owner, expectedRevision, next) {
      return huntStorage(() =>
        sqlite.transaction(() => {
          if (LedgerProfile.ownerId(next.profileId) !== owner)
            return LedgerResult.error(
              "access_denied",
              "Hunt owner does not match the selected profile.",
            );
          if (BonusHunt.active(next) && active(owner, next.id))
            return LedgerResult.error(
              "hunt_conflict",
              "Finish or archive your active hunt before reopening this one.",
            );
          const previous = z
            .object({ status: z.enum(["collecting", "opening", "completed", "archived"]) })
            .nullable()
            .parse(
              sqlite
                .query(
                  "SELECT status FROM bonus_hunts WHERE owner_id = ? AND id = ? AND revision = ?",
                )
                .get(owner, next.id, expectedRevision),
            );
          const updated = sqlite
            .query(
              "UPDATE bonus_hunts SET status = ?, revision = ?, payload = ? WHERE owner_id = ? AND id = ? AND revision = ?",
            )
            .run(
              next.phase.kind,
              expectedRevision + 1,
              JSON.stringify(bonusHuntSchema.parse({ ...next, revision: expectedRevision + 1 })),
              owner,
              next.id,
              expectedRevision,
            );
          if (updated.changes === 1) {
            if (
              BonusHunt.active(next) &&
              previous &&
              (previous.status === "completed" || previous.status === "archived")
            )
              sqlite
                .query(
                  "UPDATE hunt_overlays SET target_hunt_id = ?, revision = revision + 1 WHERE owner_id = ? AND target_hunt_id IS NOT ?",
                )
                .run(next.id, owner, next.id);
            else if (next.phase.kind === "archived")
              sqlite
                .query(
                  "UPDATE hunt_overlays SET target_hunt_id = NULL, revision = revision + 1 WHERE owner_id = ? AND target_hunt_id = ?",
                )
                .run(owner, next.id);
          }
          return updated.changes === 1
            ? LedgerResult.ok({ ...next, revision: expectedRevision + 1 })
            : LedgerResult.error(
                "hunt_conflict",
                "This hunt changed in another tab. Your input is still in the form; reload the hunt before retrying.",
              );
        })(),
      );
    },
  };
}

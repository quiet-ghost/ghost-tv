import type { Database } from "bun:sqlite";
import { z } from "zod";
import { bonusHuntSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { BonusHunt } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import { huntOverlayRecordSchema } from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import type {
  HuntOverlayExpected,
  HuntOverlayRecord,
  HuntOverlayStore,
} from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import { LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { HuntOverlayCredential } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";

const storedRow = z.object({
  owner_id: z.string(),
  revision: z.number().int().nonnegative(),
  target_hunt_id: z.uuid().nullable(),
  settings_payload: z.string(),
  token_digest: z.string().nullable(),
  credential_payload: z.string().nullable(),
});
type OverlayRow = z.infer<typeof storedRow>;
type OverlayChange =
  | { kind: "settings"; settings: HuntOverlaySettings }
  | { kind: "link"; credential: HuntOverlayCredential }
  | { kind: "revoke" }
  | { kind: "target"; huntId: string | null };

function decodeRecord(row: OverlayRow): HuntOverlayRecord {
  if ((row.token_digest === null) !== (row.credential_payload === null))
    throw new Error("Overlay credential columns disagree");
  return huntOverlayRecordSchema.parse({
    ownerId: row.owner_id,
    revision: row.revision,
    targetHuntId: row.target_hunt_id,
    settings: JSON.parse(row.settings_payload),
    link:
      row.token_digest === null
        ? { kind: "disabled" }
        : {
            kind: "active",
            credential: {
              digest: row.token_digest,
              sealed: row.credential_payload === null ? null : JSON.parse(row.credential_payload),
            },
          },
  });
}

async function overlayStorage<T>(work: () => LedgerResult<T>): Promise<LedgerResult<T>> {
  try {
    return work();
  } catch (error) {
    console.error("hunt_overlay_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access the stream overlay. No partial write was committed. Check database availability and retry.",
    );
  }
}

/** Source reads resolve authorization and hunt selection inside one SQLite snapshot. */
export function createLocalHuntOverlays(sqlite: Database): HuntOverlayStore {
  const read = (owner: string) => {
    const row = storedRow
      .nullable()
      .parse(sqlite.query("SELECT * FROM hunt_overlays WHERE owner_id = ?").get(owner));
    return row ? decodeRecord(row) : null;
  };
  const initialTarget = (owner: string) => {
    const row = z
      .object({ id: z.uuid() })
      .nullable()
      .parse(
        sqlite
          .query(
            "SELECT id FROM bonus_hunts WHERE owner_id = ? AND status IN ('collecting','opening','completed') ORDER BY CASE WHEN status IN ('collecting','opening') THEN 0 ELSE 1 END, json_extract(payload, '$.phase.closedAt') DESC, id DESC LIMIT 1",
          )
          .get(owner),
      );
    return row?.id ?? null;
  };
  const readHunt = (
    owner: string,
    id: string | null,
    missingCode: "not_found" | "storage_unavailable" = "storage_unavailable",
  ): LedgerResult<BonusHunt | null> => {
    if (id === null) return LedgerResult.ok(null);
    const row = z
      .object({ payload: z.string() })
      .nullable()
      .parse(
        sqlite
          .query("SELECT payload FROM bonus_hunts WHERE owner_id = ? AND id = ?")
          .get(owner, id),
      );
    if (!row)
      return LedgerResult.error(
        missingCode,
        "This hunt is unavailable for the selected profile. Reload Bonus Hunts and choose an available hunt.",
      );
    const hunt = bonusHuntSchema.parse(JSON.parse(row.payload));
    if (LedgerProfile.ownerId(hunt.profileId) !== owner || hunt.id !== id)
      return LedgerResult.error(
        "storage_unavailable",
        "The overlay hunt selection is inconsistent. Reload Bonus Hunts to inspect the source.",
      );
    return LedgerResult.ok(hunt);
  };
  const change = (owner: string, expected: HuntOverlayExpected, command: OverlayChange) =>
    overlayStorage(() =>
      sqlite.transaction(() => {
        const current = read(owner);
        if (
          expected.kind === "unconfigured"
            ? current !== null
            : current?.revision !== expected.revision
        )
          return LedgerResult.error<HuntOverlayRecord>(
            "overlay_conflict",
            "Overlay settings changed in another tab. Your draft is still here; reload saved settings before retrying.",
          );
        if (command.kind === "revoke" && !current)
          return LedgerResult.error<HuntOverlayRecord>(
            "not_found",
            "Generate a stream overlay link before disabling it.",
          );
        if (command.kind === "target" && command.huntId !== null) {
          const selected = readHunt(owner, command.huntId, "not_found");
          if (!selected.ok) return selected;
        }
        const next = huntOverlayRecordSchema.parse({
          ownerId: owner,
          revision: current ? current.revision + 1 : 0,
          targetHuntId:
            command.kind === "target"
              ? command.huntId
              : current
                ? current.targetHuntId
                : initialTarget(owner),
          settings:
            command.kind === "settings"
              ? command.settings
              : (current?.settings ?? HuntOverlaySettings.defaults()),
          link:
            command.kind === "link"
              ? { kind: "active", credential: command.credential }
              : command.kind === "revoke"
                ? { kind: "disabled" }
                : (current?.link ?? { kind: "disabled" }),
        });
        sqlite
          .query(
            "INSERT INTO hunt_overlays (owner_id,revision,target_hunt_id,settings_payload,token_digest,credential_payload) VALUES (?,?,?,?,?,?) ON CONFLICT(owner_id) DO UPDATE SET revision=excluded.revision,target_hunt_id=excluded.target_hunt_id,settings_payload=excluded.settings_payload,token_digest=excluded.token_digest,credential_payload=excluded.credential_payload",
          )
          .run(
            owner,
            next.revision,
            next.targetHuntId,
            JSON.stringify(next.settings),
            next.link.kind === "active" ? next.link.credential.digest : null,
            next.link.kind === "active" ? JSON.stringify(next.link.credential.sealed) : null,
          );
        return LedgerResult.ok(next);
      })(),
    );
  return {
    read(owner) {
      return overlayStorage(() => LedgerResult.ok(read(owner)));
    },
    saveSettings(owner, expected, settings) {
      return change(owner, expected, { kind: "settings", settings });
    },
    replaceLink(owner, expected, credential) {
      return change(owner, expected, { kind: "link", credential });
    },
    revokeLink(owner, expected) {
      return change(owner, expected, { kind: "revoke" });
    },
    selectHunt(owner, expected, huntId) {
      return change(owner, expected, { kind: "target", huntId });
    },
    readAuthorizedSnapshot(digest) {
      return overlayStorage(() =>
        sqlite.transaction(() => {
          const row = storedRow
            .nullable()
            .parse(sqlite.query("SELECT * FROM hunt_overlays WHERE token_digest = ?").get(digest));
          if (!row)
            return LedgerResult.error(
              "overlay_link_invalid",
              "This overlay link is unavailable. Copy the current link from Widgets.",
            );
          const record = decodeRecord(row);
          const hunt = readHunt(record.ownerId, record.targetHuntId);
          return hunt.ok
            ? LedgerResult.ok({
                revision: record.revision,
                settings: record.settings,
                hunt: hunt.value,
              })
            : hunt;
        })(),
      );
    },
    preview(owner, settings) {
      return overlayStorage(() =>
        sqlite.transaction(() => {
          const record = read(owner);
          const hunt = readHunt(owner, record ? record.targetHuntId : initialTarget(owner));
          return hunt.ok
            ? LedgerResult.ok({ revision: record?.revision ?? 0, settings, hunt: hunt.value })
            : hunt;
        })(),
      );
    },
  };
}

import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  hostOwnerGrantSchema,
  hostOwnerSignedOutSchema,
} from "@ghost-stream/domain/host/host-owner.ts";
import type {
  HostOwnerGrant,
  HostOwnerRecord,
  HostOwnerStore,
} from "@ghost-stream/domain/host/host-owner.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedOwner = z.object({ user_id: z.string(), revision: z.string(), payload: z.string() });

function ownerStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("host_owner_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access the owner record. Check the database and retry; credentials were not logged.",
    );
  }
}

const encode = (grant: HostOwnerGrant) => JSON.stringify(hostOwnerGrantSchema.parse(grant));

/** A signed-out row is tagged; a signed-in row is the grant itself, as stored before signing out existed. */
const storedPayload = z.union([hostOwnerSignedOutSchema, hostOwnerGrantSchema]);

/** The install's single owner row; every token write is conditional on the revision it replaces. */
export function createLocalHostOwner(sqlite: Database): HostOwnerStore {
  const record = (): LedgerResult<HostOwnerRecord | null> =>
    ownerStorage<HostOwnerRecord | null>(() => {
      const row = sqlite
        .query("SELECT user_id, revision, payload FROM host_owner WHERE slot = 1")
        .get();
      if (row === null) return LedgerResult.ok(null);
      const stored = storedOwner.parse(row);
      const payload = storedPayload.parse(JSON.parse(stored.payload));
      if (payload.userId !== stored.user_id || payload.revision !== stored.revision)
        throw new Error("Owner columns disagree with payload");
      if ("kind" in payload)
        return LedgerResult.ok({
          kind: "signed-out",
          owner: { userId: payload.userId, login: payload.login },
          revision: payload.revision,
        });
      return LedgerResult.ok({ kind: "signed-in", grant: payload });
    });
  return {
    record,
    read() {
      const current = record();
      if (!current.ok) return current;
      return LedgerResult.ok(current.value?.kind === "signed-in" ? current.value.grant : null);
    },
    claim: (grant) =>
      ownerStorage(() => {
        const inserted = sqlite
          .query(
            "INSERT INTO host_owner (slot, user_id, revision, payload) VALUES (1, ?, ?, ?) ON CONFLICT DO NOTHING",
          )
          .run(grant.userId, grant.revision, encode(grant));
        return inserted.changes === 1
          ? LedgerResult.ok(undefined)
          : LedgerResult.error(
              "owner_conflict",
              "This install already has an owner. Sign in with the owner's Twitch account; nothing was changed.",
            );
      }),
    replace: (expectedRevision, grant) =>
      ownerStorage(() => {
        const updated = sqlite
          .query(
            "UPDATE host_owner SET revision = ?, payload = ? WHERE slot = 1 AND user_id = ? AND revision = ?",
          )
          .run(grant.revision, encode(grant), grant.userId, expectedRevision);
        return updated.changes === 1
          ? LedgerResult.ok(undefined)
          : LedgerResult.error(
              "owner_conflict",
              "The owner's Twitch sign-in changed during this request. Retry; the newer credentials were kept.",
            );
      }),
    signOut: (expectedRevision, revision) =>
      ownerStorage(() => {
        const current = record();
        if (!current.ok) return current;
        if (!current.value || current.value.kind !== "signed-in")
          return LedgerResult.error(
            "owner_conflict",
            "The owner is already signed out on this install. Nothing was changed.",
          );
        const { userId, login } = current.value.grant;
        const payload = JSON.stringify(
          hostOwnerSignedOutSchema.parse({ kind: "signed-out", userId, login, revision }),
        );
        const updated = sqlite
          .query(
            "UPDATE host_owner SET revision = ?, payload = ? WHERE slot = 1 AND user_id = ? AND revision = ?",
          )
          .run(revision, payload, userId, expectedRevision);
        return updated.changes === 1
          ? LedgerResult.ok(undefined)
          : LedgerResult.error(
              "owner_conflict",
              "The owner's Twitch sign-in changed during sign-out. Retry signing out; the saved sign-in was kept.",
            );
      }),
  };
}

import type { Database } from "bun:sqlite";
import { z } from "zod";
import { hostMemberSchema, maxHostMembers } from "@ghost-stream/domain/host/host-members.ts";
import type { HostMember, HostMemberStore } from "@ghost-stream/domain/host/host-members.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedMember = z.object({ user_id: z.string(), revision: z.number(), payload: z.string() });

function memberStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("host_members_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access paired members. Check the database and retry; no pairing was changed.",
    );
  }
}

function decode(stored: z.infer<typeof storedMember>): HostMember {
  const member = hostMemberSchema.parse(JSON.parse(stored.payload));
  if (member.userId !== stored.user_id || member.revision !== stored.revision)
    throw new Error("Member columns disagree with payload");
  return member;
}

const encode = (member: HostMember) => JSON.stringify(hostMemberSchema.parse(member));
const changed = () =>
  LedgerResult.error<never>(
    "owner_conflict",
    "This pairing changed or was removed meanwhile. Reload the members list and retry; nothing was changed.",
  );

/** Paired members; each change is conditional on the revision the caller read. */
export function createLocalHostMembers(sqlite: Database): HostMemberStore {
  const read = (userId: string) => {
    const row = sqlite
      .query("SELECT user_id, revision, payload FROM host_members WHERE user_id = ?")
      .get(userId);
    return row === null ? null : decode(storedMember.parse(row));
  };
  return {
    list: () =>
      memberStorage(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT user_id, revision, payload FROM host_members ORDER BY user_id")
            .all()
            .map((row) => decode(storedMember.parse(row))),
        ),
      ),
    read: (userId) => memberStorage(() => LedgerResult.ok(read(userId))),
    add: (member) =>
      memberStorage(() =>
        sqlite.transaction(() => {
          const count = z
            .object({ count: z.number() })
            .parse(sqlite.query("SELECT COUNT(*) AS count FROM host_members").get()).count;
          if (count >= maxHostMembers)
            return LedgerResult.error(
              "owner_conflict",
              `This install already has ${maxHostMembers} paired members. Revoke one before pairing another; nothing was changed.`,
            );
          const inserted = sqlite
            .query(
              "INSERT INTO host_members (user_id, revision, payload) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
            )
            .run(member.userId, member.revision, encode(member));
          return inserted.changes === 1
            ? LedgerResult.ok(undefined)
            : LedgerResult.error(
                "owner_conflict",
                `@${member.login} is already paired. Change their grants instead; nothing was changed.`,
              );
        })(),
      ),
    updateGrants: (userId, expectedRevision, grants) =>
      memberStorage(() => {
        const current = read(userId);
        if (!current || current.revision !== expectedRevision) return changed();
        const next = { ...current, grants, revision: current.revision + 1 };
        const updated = sqlite
          .query(
            "UPDATE host_members SET revision = ?, payload = ? WHERE user_id = ? AND revision = ?",
          )
          .run(next.revision, encode(next), userId, expectedRevision);
        return updated.changes === 1 ? LedgerResult.ok(hostMemberSchema.parse(next)) : changed();
      }),
    revoke: (userId, expectedRevision) =>
      memberStorage(() => {
        const removed = sqlite
          .query("DELETE FROM host_members WHERE user_id = ? AND revision = ?")
          .run(userId, expectedRevision);
        return removed.changes === 1 ? LedgerResult.ok(undefined) : changed();
      }),
  };
}

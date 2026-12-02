import type { Database } from "bun:sqlite";
import { z } from "zod";
import { hostInviteSchema, hostPairingLimits } from "@ghost-stream/domain/host/host-pairing.ts";
import type { HostInvite, HostPairingStore } from "@ghost-stream/domain/host/host-pairing.ts";
import type { HostMember, HostMemberStore } from "@ghost-stream/domain/host/host-members.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const storedInvite = z.object({ payload: z.string() });
const storedSession = z.object({ user_id: z.string(), last_seen_at: z.number() });

function pairingStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    if (error instanceof RolledBack)
      return LedgerResult.error(error.failure.code, error.failure.message);
    console.error("host_pairing_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access invites or paired sessions. Check the database and retry; nothing was paired.",
    );
  }
}

/** Carries an expected failure out of a transaction so it rolls back. */
class RolledBack extends Error {
  constructor(readonly failure: LedgerFailure) {
    super(failure.code);
  }
}

const decodeInvite = (stored: z.infer<typeof storedInvite>): HostInvite =>
  hostInviteSchema.parse(JSON.parse(stored.payload));

/** Invites and member sessions on one connection; redeeming pairs the member through `members` atomically. */
export function createLocalHostPairing(
  sqlite: Database,
  members: HostMemberStore,
): HostPairingStore {
  const pruneInvites = (now: number) =>
    sqlite.query("DELETE FROM host_invites WHERE expires_at <= ?").run(now);
  const unwrap = <T>(result: LedgerResult<T>): T => {
    if (!result.ok) throw new RolledBack(result.error);
    return result.value;
  };

  return {
    addInvite: (invite, codeDigest, now) =>
      pairingStorage(() =>
        sqlite.transaction(() => {
          pruneInvites(now);
          const pending = z
            .object({ count: z.number() })
            .parse(sqlite.query("SELECT COUNT(*) AS count FROM host_invites").get()).count;
          if (pending >= hostPairingLimits.pendingInvites)
            return LedgerResult.error<void>(
              "owner_conflict",
              `${hostPairingLimits.pendingInvites} invites are already pending. Cancel one or wait for it to expire; no invite was created.`,
            );
          const parsed = hostInviteSchema.parse(invite);
          sqlite
            .query(
              "INSERT INTO host_invites (id, code_digest, expires_at, payload) VALUES (?, ?, ?, ?)",
            )
            .run(parsed.id, codeDigest, Date.parse(parsed.expiresAt), JSON.stringify(parsed));
          return LedgerResult.ok(undefined);
        })(),
      ),
    invites: (now) =>
      pairingStorage(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT payload FROM host_invites WHERE expires_at > ? ORDER BY expires_at")
            .all(now)
            .map((row) => decodeInvite(storedInvite.parse(row))),
        ),
      ),
    cancelInvite: (id) =>
      pairingStorage(() =>
        sqlite.query("DELETE FROM host_invites WHERE id = ?").run(id).changes === 1
          ? LedgerResult.ok(undefined)
          : LedgerResult.error(
              "not_found",
              "This invite was already used, cancelled or has expired. Reload the invites list.",
            ),
      ),
    findInvite: (codeDigest, now) =>
      pairingStorage(() => {
        const row = sqlite
          .query("SELECT payload FROM host_invites WHERE code_digest = ? AND expires_at > ?")
          .get(codeDigest, now);
        return LedgerResult.ok(row === null ? null : decodeInvite(storedInvite.parse(row)));
      }),
    redeem: ({ codeDigest, now, member, sessionDigest }) =>
      pairingStorage(() =>
        sqlite.transaction((): LedgerResult<HostMember> => {
          const consumed = sqlite
            .query("DELETE FROM host_invites WHERE code_digest = ? AND expires_at > ?")
            .run(codeDigest, now);
          if (consumed.changes !== 1)
            throw new RolledBack({
              code: "access_denied",
              message:
                "This invite was already used, cancelled or has expired (invites last 15 minutes). Ask for a new invite; nothing was paired.",
            });
          let paired = unwrap(members.read(member.userId));
          if (!paired) {
            unwrap(members.add(member));
            paired = member;
          }
          sqlite
            .query(
              "INSERT INTO host_sessions (digest, user_id, created_at, last_seen_at) VALUES (?, ?, ?, ?)",
            )
            .run(sessionDigest, paired.userId, now, now);
          // Keep only the most recently used sessions for this member.
          sqlite
            .query(
              "DELETE FROM host_sessions WHERE user_id = ? AND digest NOT IN (SELECT digest FROM host_sessions WHERE user_id = ? ORDER BY last_seen_at DESC, created_at DESC LIMIT ?)",
            )
            .run(paired.userId, paired.userId, hostPairingLimits.sessionsPerMember);
          return LedgerResult.ok(paired);
        })(),
      ),
    session: (digest, now) =>
      pairingStorage(() => {
        const row = sqlite
          .query("SELECT user_id, last_seen_at FROM host_sessions WHERE digest = ?")
          .get(digest);
        if (row === null) return LedgerResult.ok(null);
        const session = storedSession.parse(row);
        if (session.last_seen_at + hostPairingLimits.sessionIdleMs <= now) {
          sqlite.query("DELETE FROM host_sessions WHERE digest = ?").run(digest);
          return LedgerResult.ok(null);
        }
        if (session.last_seen_at + hostPairingLimits.sessionTouchMs <= now)
          sqlite
            .query("UPDATE host_sessions SET last_seen_at = ? WHERE digest = ?")
            .run(now, digest);
        return LedgerResult.ok(twitchUserIdSchema.parse(session.user_id));
      }),
    endSession: (digest) =>
      pairingStorage(() => {
        sqlite.query("DELETE FROM host_sessions WHERE digest = ?").run(digest);
        return LedgerResult.ok(undefined);
      }),
  };
}

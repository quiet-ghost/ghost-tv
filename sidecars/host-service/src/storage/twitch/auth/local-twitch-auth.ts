import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  twitchAccountSchema,
  twitchSessionSchema,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthStore } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedAccount = z.object({
  user_id: z.string(),
  revision: z.string(),
  payload: z.string(),
});
const changed = () =>
  LedgerResult.error<never>(
    "access_denied",
    "The Twitch connection changed during this request. Refresh the connection; stale credentials were not restored.",
  );

function authStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("twitch_auth_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access Twitch account storage. Check database availability and retry; credentials were not logged.",
    );
  }
}

function decodeAccount(row: z.infer<typeof storedAccount>) {
  const account = twitchAccountSchema.parse(JSON.parse(row.payload));
  if (row.user_id !== account.userId || row.revision !== account.revision)
    throw new Error("Twitch account columns disagree");
  return account;
}

/** No account cache: every action observes same-connection writes and other connections' revocations. */
export function createLocalTwitchAuth(sqlite: Database): TwitchAuthStore {
  return {
    accounts: () =>
      authStorage(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT * FROM twitch_accounts")
            .all()
            .map((row) => decodeAccount(storedAccount.parse(row))),
        ),
      ),
    account: (userId) =>
      authStorage(() => {
        const row = sqlite.query("SELECT * FROM twitch_accounts WHERE user_id = ?").get(userId);
        return LedgerResult.ok(row === null ? null : decodeAccount(storedAccount.parse(row)));
      }),
    session: (digest, now) =>
      authStorage(() => {
        const row = sqlite
          .query(
            "SELECT digest, user_id AS userId, expires_at AS expiresAt FROM twitch_sessions WHERE digest = ? AND expires_at > ?",
          )
          .get(digest, now);
        return LedgerResult.ok(row === null ? null : twitchSessionSchema.parse(row));
      }),
    renewSession: (session, now) =>
      authStorage(() => {
        const parsed = twitchSessionSchema.parse(session);
        // Renewal never recreates a logged-out/expired session or shortens a concurrent renewal.
        const row = sqlite
          .query(
            "UPDATE twitch_sessions SET expires_at = MAX(expires_at, ?) WHERE digest = ? AND user_id = ? AND expires_at > ? RETURNING digest, user_id AS userId, expires_at AS expiresAt",
          )
          .get(parsed.expiresAt, parsed.digest, parsed.userId, now);
        return row === null ? changed() : LedgerResult.ok(twitchSessionSchema.parse(row));
      }),
    connect: (account, session) =>
      authStorage(() =>
        sqlite
          .transaction(() => {
            if (account.userId !== session.userId) return changed();
            const parsedAccount = twitchAccountSchema.parse(account);
            const parsedSession = twitchSessionSchema.parse(session);
            sqlite
              .query(
                "INSERT INTO twitch_accounts (user_id, revision, payload) VALUES (?, ?, ?) ON CONFLICT(user_id) DO UPDATE SET revision = excluded.revision, payload = excluded.payload",
              )
              .run(account.userId, account.revision, JSON.stringify(parsedAccount));
            sqlite
              .query("DELETE FROM twitch_sessions WHERE expires_at <= ?")
              .run(account.validatedAt);
            sqlite
              .query(
                "DELETE FROM twitch_sessions WHERE user_id = ? AND digest NOT IN (SELECT digest FROM twitch_sessions WHERE user_id = ? ORDER BY expires_at DESC, digest LIMIT 15)",
              )
              .run(account.userId, account.userId);
            sqlite
              .query("INSERT INTO twitch_sessions (digest, user_id, expires_at) VALUES (?, ?, ?)")
              .run(parsedSession.digest, parsedSession.userId, parsedSession.expiresAt);
            return LedgerResult.ok(undefined);
          })
          .immediate(),
      ),
    update: (account, expectedRevision) =>
      authStorage(() => {
        const parsed = twitchAccountSchema.parse(account);
        const result = sqlite
          .query(
            "UPDATE twitch_accounts SET revision = ?, payload = ? WHERE user_id = ? AND revision = ?",
          )
          .run(account.revision, JSON.stringify(parsed), account.userId, expectedRevision);
        return result.changes === 1 ? LedgerResult.ok(undefined) : changed();
      }),
    remove: (userId, expectedRevision) =>
      authStorage(() => {
        const result = sqlite
          .query("DELETE FROM twitch_accounts WHERE user_id = ? AND revision = ?")
          .run(userId, expectedRevision);
        // Bun includes cascaded session deletions in changes; zero alone means the revision lost.
        return result.changes > 0 ? LedgerResult.ok(undefined) : changed();
      }),
    logout: (digest) =>
      authStorage(() => {
        sqlite.query("DELETE FROM twitch_sessions WHERE digest = ?").run(digest);
        return LedgerResult.ok(undefined);
      }),
  };
}

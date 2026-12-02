import { expect, it } from "bun:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createLocalLedger } from "../../local-ledger";
import { createTwitchTokenVault } from "../../../adapters/twitch/auth/twitch-token-vault";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";

it("persists encrypted grants and renewed hashed sessions across restart and rejects stale writes after cross-connection revocation", async () => {
  const directory = mkdtempSync(join(tmpdir(), "twitch-auth-test-"));
  const path = join(directory, "ledger.sqlite");
  const userId = twitchUserIdSchema.parse("123");
  const vault = await createTwitchTokenVault("ab".repeat(32), "dev-app");
  if (!vault.ok) throw new Error(vault.error.message);
  const sealed = await vault.value.seal(userId, {
    accessToken: "private-access-token",
    refreshToken: "private-refresh-token",
  });
  if (!sealed.ok) throw new Error(sealed.error.message);
  const secret = vault.value.secret();
  const session = { digest: await vault.value.digest(secret), userId, expiresAt: 100_000 };
  const renewed = { ...session, expiresAt: 200_000 };
  const account = {
    userId,
    login: "ghost",
    scopes: ["user:read:chat"],
    expiresAt: 50_000,
    validatedAt: 1000,
    revision: vault.value.revision(),
    tokens: sealed.value,
  } satisfies TwitchAccount;
  try {
    const first = createLocalLedger(path);
    try {
      expect(first.twitch.connect({ ...account, scopes: [...account.scopes] }, session).ok).toBe(
        true,
      );
      expect(first.twitch.renewSession(renewed, 2000)).toEqual({ ok: true, value: renewed });
      expect(first.twitch.renewSession(session, 2000)).toEqual({ ok: true, value: renewed });
    } finally {
      first.close();
    }
    const bytes = readFileSync(path).toString();
    for (const value of ["private-access-token", "private-refresh-token", secret])
      expect(bytes).not.toContain(value);
    const reopened = createLocalLedger(path);
    const other = createLocalLedger(path);
    try {
      expect(reopened.twitch.session(session.digest, 2000)).toEqual({ ok: true, value: renewed });
      expect(reopened.twitch.account(userId)).toEqual({ ok: true, value: account });
      expect(
        reopened.twitch.renewSession({ ...renewed, userId: twitchUserIdSchema.parse("456") }, 2000)
          .ok,
      ).toBe(false);
      expect(reopened.twitch.renewSession({ ...renewed, expiresAt: 300_000 }, 200_000).ok).toBe(
        false,
      );
      expect(other.twitch.remove(userId, account.revision).ok).toBe(true);
      expect(reopened.twitch.session(session.digest, 2000)).toEqual({ ok: true, value: null });
      expect(reopened.twitch.renewSession(renewed, 2000).ok).toBe(false);
      expect(
        reopened.twitch.update(
          { ...account, scopes: [...account.scopes], revision: vault.value.revision() },
          account.revision,
        ).ok,
      ).toBe(false);
      expect(reopened.twitch.account(userId)).toEqual({ ok: true, value: null });
    } finally {
      reopened.close();
      other.close();
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

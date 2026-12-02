import { expect, test } from "bun:test";
import { createTwitchRuntime } from "./twitch-runtime";
import { createLocalLedger } from "../storage/local-ledger";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";

const ghost = twitchUserIdSchema.parse("101");
const membera = twitchUserIdSchema.parse("202");
const now = () => new Date("2026-09-26T12:00:00.000Z");

function initialize(database: ReturnType<typeof createLocalLedger>, tokenKey: string) {
  return createTwitchRuntime({
    settings: {
      clientId: "runtimefixture",
      clientSecret: "fixture-secret",
      redirectUri: "http://localhost:5174/api/twitch/callback",
      tokenKey,
    },
    origin: "http://localhost:5174",
    roster: HostRoster.fixed({ userId: ghost, login: "ghost" }, [
      { userId: membera, grants: ["calls"] },
    ]),
    authStore: database.twitch,
    catalogStore: database.ledger.catalog,
    callStore: database.calls,
    giveawayStore: database.giveaways,
    chatWorkspaceStore: database.chatWorkspace,
    chatLogStore: database.chatLogs,
    catalog: createGameCatalogService(database.ledger.catalog, null, now),
    now,
  });
}

test("Twitch runtime closes its collector before SQLite and rejects later collection", async () => {
  const database = createLocalLedger(":memory:");
  try {
    const initialized = await initialize(database, "ab".repeat(32));
    expect(initialized.ok).toBe(true);
    if (!initialized.ok) throw new Error(initialized.error.message);
    const runtime = initialized.value;
    try {
      expect(await runtime.api.auth.status(undefined)).toEqual({
        ok: true,
        value: {
          status: { kind: "signed_out", connectionOrigin: "http://localhost:5174" },
          sessionMaxAgeSeconds: 0,
        },
      });
      runtime.startMaintenance();
      runtime.startMaintenance();
      const closing = runtime.close();
      expect(runtime.close()).toBe(closing);
      await closing;
      expect(await runtime.api.calls.collector.start(ghost)).toEqual({
        ok: false,
        error: {
          code: "access_denied",
          message: "This channel cannot run a collector in the current workspace.",
        },
      });
      // A late startup callback must not revive maintenance after shutdown.
      runtime.startMaintenance();
      expect((await database.ledger.workspace("ghost")).ok).toBe(true);
    } finally {
      await runtime.close();
    }
  } finally {
    database.close();
  }
});

test("Twitch runtime initialization failure leaves database ownership with its caller", async () => {
  const database = createLocalLedger(":memory:");
  try {
    const initialized = await initialize(database, "invalid-key");
    expect(initialized.ok).toBe(false);
    expect((await database.ledger.workspace("ghost")).ok).toBe(true);
  } finally {
    database.close();
  }
});

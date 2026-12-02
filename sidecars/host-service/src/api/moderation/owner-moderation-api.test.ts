import { expect, it } from "bun:test";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  TwitchModeration,
  twitchModerationSnapshotSchema,
  twitchUnbanPageSchema,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { TwitchModerationCommand } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import { createOwnerTwitchRuntime } from "../../server/owner-twitch-runtime";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";

const ownerId = twitchUserIdSchema.parse("1001");
const hostId = twitchUserIdSchema.parse("4004");
const now = () => new Date("2026-11-10T12:00:00Z");
const scopes = [...TwitchModeration.requestedScopes];
const owner: TwitchAuthorizedAccount = {
  account: twitchAccountSchema.parse({
    userId: "1001",
    login: "sampleviewer",
    scopes,
    expiresAt: 2_000_000_000_000,
    validatedAt: 1_900_000_000_000,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  }),
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
};

/** `hostRole` is the owner's Twitch role in the joined workspace's channel. */
async function fixture(hostRole: "viewer" | "moderator" = "viewer") {
  const database = createLocalLedger(":memory:");
  database.hostOwner.claim({
    userId: ownerId,
    login: "sampleviewer",
    revision: crypto.randomUUID(),
    scopes,
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  database.hostWorkspaces.save({
    id: crypto.randomUUID(),
    origin: "https://f00dfeed12345678.abc.opentunnel.xyz",
    host: { userId: hostId, login: "membera" },
    member: { userId: ownerId, login: "sampleviewer", grants: ["calls"] },
    pairedAt: now().toISOString(),
    sealed: { nonce: "c".repeat(24), ciphertext: "d".repeat(64) },
  });
  const acted: { token: string; channel: string; command: TwitchModerationCommand }[] = [];
  const cursors: (string | null)[] = [];
  const runtime = await createOwnerTwitchRuntime({
    clientId: "public-client",
    token: { account: async () => LedgerResult.ok(owner), ownerId: () => LedgerResult.ok(ownerId) },
    roles: { role: async () => LedgerResult.ok("broadcaster") },
    roster: HostRoster.fromStores(database.hostOwner, database.hostMembers),
    hostOwner: database.hostOwner,
    hostMembers: database.hostMembers,
    giveawayStore: database.giveaways,
    callStore: database.calls,
    catalogStore: database.ledger.catalog,
    catalog: createGameCatalogService(database.ledger.catalog, null, now),
    hostWorkspaces: database.hostWorkspaces,
    chatWorkspaceStore: database.chatWorkspace,
    chatLogStore: database.chatLogs,
    now,
    chatSource: { connect: () => ({ update: () => undefined, close: () => undefined }) },
    moderationEvents: { connect: () => ({ close: () => undefined }) },
    moderationSource: {
      // The owner broadcasts their own channel and is only a viewer in the joined one.
      role: async (_account, channel) =>
        LedgerResult.ok(channel === ownerId ? "broadcaster" : hostRole),
      moderatorOf: async () => LedgerResult.ok(false),
      settings: async () =>
        LedgerResult.ok({
          slow_mode: false,
          slow_mode_wait_time: null,
          follower_mode: false,
          follower_mode_duration: null,
          subscriber_mode: false,
          emote_mode: false,
          unique_chat_mode: false,
        }),
      pinned: async () => LedgerResult.ok(null),
      shield: async () => LedgerResult.ok(false),
      unbanRequests: async (_account, _channel, cursor) => {
        cursors.push(cursor);
        return LedgerResult.ok({ requests: [], cursor: null });
      },
      act: async (account, channel, command) => {
        acted.push({ token: account.tokens.accessToken, channel, command });
        return LedgerResult.ok(undefined);
      },
    },
  });
  let actor: LedgerActor = LedgerActor.owner;
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    now,
    resolveActor: async () => LedgerResult.ok(actor),
    ownerTwitch: runtime,
  });
  const post = (path: string, body: TwitchModerationCommand) =>
    app.request(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  return {
    database,
    runtime,
    app,
    post,
    acted,
    cursors,
    as: (next: LedgerActor) => {
      actor = next;
    },
  };
}

it("moderates with the owner's own token and real role, only in this device's chat channels", async () => {
  const f = await fixture();
  try {
    const own = twitchModerationSnapshotSchema.parse(
      await (await f.app.request(`/api/moderation/${ownerId}`)).json(),
    );
    expect(own).toMatchObject({ kind: "moderator", role: "broadcaster", channelId: ownerId });
    const joined = twitchModerationSnapshotSchema.parse(
      await (await f.app.request(`/api/moderation/${hostId}`)).json(),
    );
    expect(joined.kind).toBe("viewer");

    const banned = await f.post(`/api/moderation/${ownerId}/actions`, {
      kind: "timeout",
      userId: twitchUserIdSchema.parse("3003"),
      seconds: 600,
      reason: "spam",
    });
    expect(await banned.json()).toEqual({ ok: true });
    expect(f.acted).toEqual([
      {
        token: "owner-token",
        channel: ownerId,
        command: {
          kind: "timeout",
          userId: twitchUserIdSchema.parse("3003"),
          seconds: 600,
          reason: "spam",
        },
      },
    ]);
    // Being a viewer in the joined channel means no action is sent there.
    const refused = await f.post(`/api/moderation/${hostId}/actions`, { kind: "clear" });
    expect(refused.status).toBe(403);
    expect((await f.app.request("/api/moderation/9999")).status).toBe(403);
    expect(f.acted).toHaveLength(1);

    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request(`/api/moderation/${ownerId}`)).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("pages unban requests by cursor and reconnects private feeds only where the owner moderates", async () => {
  const f = await fixture();
  try {
    const first = await f.app.request(`/api/moderation/${ownerId}/requests`);
    expect(twitchUnbanPageSchema.parse(await first.json())).toEqual({ requests: [], cursor: null });
    const next = await f.app.request(`/api/moderation/${ownerId}/requests?after=next%2Fpage`);
    expect(next.status).toBe(200);
    expect(f.cursors).toEqual([null, "next/page"]);
    const unknown = await f.app.request(`/api/moderation/${ownerId}/requests?before=x`);
    expect(unknown.status).toBe(400);
    expect(f.cursors).toHaveLength(2);

    const reconnect = (channel: string) =>
      f.app.request(`/api/moderation/${channel}/reconnect`, { method: "POST" });
    const own = await reconnect(ownerId);
    expect(await own.json()).toEqual({ ok: true });
    expect((await reconnect(hostId)).status).toBe(403);
    expect((await reconnect("not-a-channel")).status).toBe(400);
    expect(f.acted).toEqual([]);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("keeps moderator, VIP, raid and marker commands to the broadcaster while a moderator can send a Shoutout", async () => {
  const f = await fixture("moderator");
  try {
    const snapshot = twitchModerationSnapshotSchema.parse(
      await (await f.app.request(`/api/moderation/${hostId}`)).json(),
    );
    expect(snapshot).toMatchObject({ kind: "moderator", role: "moderator" });
    const actions = snapshot.kind === "moderator" ? snapshot.actions : [];
    expect(actions).toContain("shoutout");
    expect(actions).not.toContain("add_vip");
    const target = twitchUserIdSchema.parse("3003");
    for (const command of [
      { kind: "add_vip", userId: target },
      { kind: "raid", userId: target },
      { kind: "marker", description: "" },
    ] satisfies TwitchModerationCommand[]) {
      const refused = await f.post(`/api/moderation/${hostId}/actions`, command);
      expect(refused.status).toBe(403);
    }
    expect(f.acted).toEqual([]);
    const shoutout = await f.post(`/api/moderation/${hostId}/actions`, {
      kind: "shoutout",
      userId: target,
    });
    expect(await shoutout.json()).toEqual({ ok: true });
    const vip = await f.post(`/api/moderation/${ownerId}/actions`, {
      kind: "add_vip",
      userId: target,
    });
    expect(await vip.json()).toEqual({ ok: true });
    expect(f.acted.map(({ channel, command }) => [channel, command.kind])).toEqual([
      [hostId, "shoutout"],
      [ownerId, "add_vip"],
    ]);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

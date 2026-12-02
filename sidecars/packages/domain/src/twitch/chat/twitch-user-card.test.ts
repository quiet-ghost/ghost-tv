import { expect, it } from "bun:test";
import { LedgerActor } from "../../ledger-profile.ts";
import { LedgerResult } from "../../ledger-result.ts";
import { twitchAccountSchema } from "../auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth.ts";
import { twitchUserIdSchema } from "../auth/twitch-identity.ts";
import type { TwitchUserId } from "../auth/twitch-identity.ts";
import { twitchChatMessageSchema } from "./twitch-chat.ts";
import type { TwitchChatMessage } from "./twitch-chat.ts";
import {
  TwitchUserCard,
  createTwitchUserCardService,
  twitchUserCardSchema,
} from "./twitch-user-card.ts";
import type { TwitchUserCardRole, TwitchUserCardSource } from "./twitch-user-card.ts";

const ownerId = twitchUserIdSchema.parse("1001");
const otherChannel = twitchUserIdSchema.parse("4004");
const viewerId = twitchUserIdSchema.parse("3003");
const allScopes = [
  "moderator:read:followers",
  "channel:read:subscriptions",
  "channel:manage:moderators",
  "channel:manage:vips",
  "moderator:manage:banned_users",
];

function account(scopes: readonly string[]): TwitchAuthorizedAccount {
  return {
    account: twitchAccountSchema.parse({
      userId: ownerId,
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
}

function message(badges: readonly { setId: string; version: string; months?: number }[]) {
  return twitchChatMessageSchema.parse({
    id: "m1",
    channelId: ownerId,
    userId: viewerId,
    name: "Viewer",
    login: "viewer",
    text: "hi",
    color: null,
    badges,
    parts: [{ kind: "text", text: "hi" }],
    reply: null,
    source: null,
    receivedAt: "2026-11-10T11:59:00.000Z",
  });
}

/** A fake Helix that answers every read, recording what was asked with which token. */
function fixture(overrides: Partial<TwitchUserCardSource> = {}, role?: TwitchUserCardRole) {
  const reads: string[] = [];
  let clock = Date.parse("2026-11-10T12:00:00Z");
  const source: TwitchUserCardSource = {
    async profile(acting, userId) {
      reads.push(`profile:${acting.tokens.accessToken}:${userId}`);
      return LedgerResult.ok({
        login: "viewer",
        displayName: "Viewer",
        profileImageUrl: "https://static-cdn.jtvnw.net/jtv_user_pictures/viewer-300x300.png",
        createdAt: "2020-03-03T10:00:00Z",
        broadcasterType: "affiliate",
      });
    },
    async follow(_, channel, userId) {
      reads.push(`follow:${channel}:${userId}`);
      return LedgerResult.ok({ kind: "following", since: "2024-03-03T10:00:00Z" });
    },
    async subscription() {
      reads.push("subscription");
      return LedgerResult.ok({ tier: "tier_1", gifter: null });
    },
    async moderator() {
      reads.push("moderator");
      return LedgerResult.ok(false);
    },
    async vip() {
      reads.push("vip");
      return LedgerResult.ok(true);
    },
    async ban() {
      reads.push("ban");
      return LedgerResult.ok({ kind: "none" });
    },
    ...overrides,
  };
  const service = createTwitchUserCardService({
    source,
    role:
      role ??
      (async (acting, channel) =>
        LedgerResult.ok(acting.identity.userId === channel ? "broadcaster" : "moderator")),
    now: () => clock,
  });
  const card = (
    channel: TwitchUserId,
    latest: TwitchChatMessage | null,
    options: { scopes?: readonly string[]; fresh?: boolean; userId?: TwitchUserId } = {},
  ) =>
    service
      .card(
        account(options.scopes ?? allScopes),
        channel,
        options.userId ?? viewerId,
        latest,
        options.fresh ?? false,
      )
      .then((value) => twitchUserCardSchema.parse(value));
  return {
    reads,
    card,
    advance: (ms: number) => {
      clock += ms;
    },
  };
}

it("reads every part in the owner's own channel from Twitch, with months from the subscriber badge", async () => {
  const f = fixture();
  const card = await f.card(ownerId, message([{ setId: "subscriber", version: "12", months: 14 }]));
  expect(card).toEqual({
    channelId: ownerId,
    userId: viewerId,
    broadcaster: false,
    profile: {
      kind: "ready",
      value: {
        login: "viewer",
        displayName: "Viewer",
        profileImageUrl: "https://static-cdn.jtvnw.net/jtv_user_pictures/viewer-300x300.png",
        createdAt: "2020-03-03T10:00:00Z",
        broadcasterType: "affiliate",
      },
    },
    follow: { kind: "ready", value: { kind: "following", since: "2024-03-03T10:00:00Z" } },
    subscription: {
      kind: "ready",
      value: { kind: "subscribed", tier: "tier_1", gifter: null, months: 14 },
    },
    moderator: { kind: "ready", value: { value: false, source: "twitch" } },
    vip: { kind: "ready", value: { value: true, source: "twitch" } },
    ban: { kind: "ready", value: { kind: "none" } },
    readAt: "2026-11-10T12:00:00.000Z",
  });
  expect(f.reads.toSorted()).toEqual(
    [
      `profile:owner-token:${viewerId}`,
      `follow:${ownerId}:${viewerId}`,
      "subscription",
      "moderator",
      "vip",
      "ban",
    ].toSorted(),
  );
});

it("reuses Twitch's answers for thirty seconds, unless fresh, while badge parts follow the latest message", async () => {
  const f = fixture();
  await f.card(ownerId, null);
  const count = f.reads.length;
  const again = await f.card(ownerId, message([{ setId: "subscriber", version: "0", months: 2 }]));
  expect(f.reads).toHaveLength(count);
  expect(again.subscription).toEqual({
    kind: "ready",
    value: { kind: "subscribed", tier: "tier_1", gifter: null, months: 2 },
  });
  await f.card(ownerId, null, { fresh: true });
  expect(f.reads).toHaveLength(count * 2);
  f.advance(TwitchUserCard.limits.cacheMs);
  await f.card(ownerId, null);
  expect(f.reads).toHaveLength(count * 3);
});

it("says why each part is missing: scopes, Twitch errors, and no such user", async () => {
  const f = fixture({
    async profile() {
      return LedgerResult.ok(null);
    },
    async ban() {
      return LedgerResult.error("request_failed", "Twitch could not answer this read (HTTP 500).");
    },
  });
  const card = await f.card(ownerId, null, { scopes: ["moderator:manage:banned_users"] });
  expect(card.profile).toMatchObject({ kind: "unavailable", reason: "not_found" });
  for (const part of [card.follow, card.subscription, card.moderator, card.vip])
    expect(part).toMatchObject({ kind: "unavailable", reason: "missing_scope" });
  expect(card.follow).toMatchObject({
    message: expect.stringContaining("moderator:read:followers"),
  });
  expect(card.ban).toEqual({
    kind: "unavailable",
    reason: "twitch_error",
    message: "Twitch could not answer this read (HTTP 500).",
  });
  // Nothing is read without the scope it needs.
  expect(f.reads).toEqual([]);
});

it("shows gifts, bans and timeouts as Twitch reports them, and an expired timeout as none", async () => {
  const gifted = fixture({
    async subscription() {
      return LedgerResult.ok({
        tier: "tier_3",
        gifter: {
          kind: "user",
          userId: twitchUserIdSchema.parse("5005"),
          login: "crewmod",
          name: "CrewMod",
        },
      });
    },
    async ban() {
      return LedgerResult.ok({
        kind: "timed_out",
        since: "2026-11-10T11:58:00Z",
        until: "2026-11-10T12:08:00Z",
        reason: "caps",
        moderator: "CrewMod",
      });
    },
  });
  const card = await gifted.card(ownerId, null);
  expect(card.subscription).toEqual({
    kind: "ready",
    value: {
      kind: "subscribed",
      tier: "tier_3",
      gifter: {
        kind: "user",
        userId: twitchUserIdSchema.parse("5005"),
        login: "crewmod",
        name: "CrewMod",
      },
      months: null,
    },
  });
  expect(card.ban).toMatchObject({ kind: "ready", value: { kind: "timed_out", reason: "caps" } });
  gifted.advance(10 * 60_000);
  expect((await gifted.card(ownerId, null)).ban).toEqual({
    kind: "ready",
    value: { kind: "none" },
  });

  const none = fixture({
    async subscription() {
      return LedgerResult.ok(null);
    },
    async follow() {
      return LedgerResult.ok({ kind: "not_following" });
    },
  });
  const plain = await none.card(ownerId, null);
  expect(plain.subscription).toEqual({ kind: "ready", value: { kind: "none" } });
  expect(plain.follow).toEqual({ kind: "ready", value: { kind: "not_following" } });
});

it("in a channel the owner moderates, infers roles and subscriptions from chat badges and says so", async () => {
  const f = fixture();
  const card = await f.card(
    otherChannel,
    message([
      { setId: "moderator", version: "1" },
      { setId: "subscriber", version: "2024", months: 26 },
    ]),
  );
  expect(card.follow).toEqual({
    kind: "ready",
    value: { kind: "following", since: "2024-03-03T10:00:00Z" },
  });
  expect(card.subscription).toEqual({
    kind: "ready",
    value: { kind: "badge", tier: "tier_2", months: 26 },
  });
  expect(card.moderator).toEqual({ kind: "ready", value: { value: true, source: "chat_badge" } });
  expect(card.vip).toEqual({ kind: "ready", value: { value: false, source: "chat_badge" } });
  expect(card.ban).toMatchObject({ kind: "unavailable", reason: "broadcaster_only" });
  // The broadcaster-only lists are never asked for another channel.
  expect(
    f.reads.filter((read) => ["subscription", "moderator", "vip", "ban"].includes(read)),
  ).toEqual([]);

  const silent = await f.card(otherChannel, null, { fresh: true });
  expect(silent.moderator).toMatchObject({ kind: "unavailable", reason: "no_chat_message" });
  expect(silent.subscription).toMatchObject({ kind: "unavailable", reason: "broadcaster_only" });
  // A low badge version does not name a tier.
  const founder = await f.card(otherChannel, message([{ setId: "subscriber", version: "6" }]));
  expect(founder.subscription).toEqual({
    kind: "ready",
    value: { kind: "badge", tier: null, months: null },
  });
});

it("as a viewer elsewhere shows only public facts, and a failed role check is a Twitch error", async () => {
  const viewer = fixture({}, async () => LedgerResult.ok("viewer"));
  const card = await viewer.card(otherChannel, message([{ setId: "vip", version: "1" }]));
  expect(card.profile.kind).toBe("ready");
  expect(card.follow).toMatchObject({ kind: "unavailable", reason: "not_moderator" });
  expect(card.ban).toMatchObject({ kind: "unavailable", reason: "not_moderator" });
  expect(card.vip).toEqual({ kind: "ready", value: { value: true, source: "chat_badge" } });
  expect(viewer.reads.some((read) => read.startsWith("follow"))).toBe(false);

  const failing = fixture({}, async () =>
    LedgerResult.error("request_failed", "Twitch moderator-channel lookup failed."),
  );
  expect((await failing.card(otherChannel, null)).follow).toEqual({
    kind: "unavailable",
    reason: "twitch_error",
    message: "Twitch moderator-channel lookup failed.",
  });
});

it("the broadcaster's own card asks Twitch nothing about following or roles in their channel", async () => {
  const f = fixture();
  const card = await f.card(ownerId, null, { userId: ownerId });
  expect(card.broadcaster).toBe(true);
  expect(card.follow).toMatchObject({ kind: "unavailable", reason: "not_applicable" });
  expect(card.moderator).toEqual({ kind: "ready", value: { value: false, source: "twitch" } });
  expect(card.subscription).toMatchObject({ kind: "unavailable", reason: "not_applicable" });
  expect(f.reads).toEqual([`profile:owner-token:${ownerId}`]);
});

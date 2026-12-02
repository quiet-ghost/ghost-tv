import { expect, it } from "bun:test";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createTwitchUserCardSource } from "./twitch-user-card";

const ownerId = twitchUserIdSchema.parse("1001");
const viewerId = twitchUserIdSchema.parse("3003");
const owner: TwitchAuthorizedAccount = {
  account: twitchAccountSchema.parse({
    userId: ownerId,
    login: "sampleviewer",
    scopes: [],
    expiresAt: 2_000_000_000_000,
    validatedAt: 1_900_000_000_000,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  }),
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: [],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
};

/** A Helix stand-in answering by path; it records each request's URL and auth headers. */
function helix(answers: Record<string, { status?: number; body: unknown }>) {
  const seen: { url: string; auth: string | null; client: string | null }[] = [];
  const source = createTwitchUserCardSource(async (request) => {
    const url = new URL(request.url);
    seen.push({
      url: `${url.pathname}${url.search}`,
      auth: request.headers.get("Authorization"),
      client: request.headers.get("Client-Id"),
    });
    const answer = answers[url.pathname.replace("/helix/", "")];
    return answer
      ? Response.json(answer.body, { status: answer.status ?? 200 })
      : Response.json({}, { status: 404 });
  }, "public-client");
  return { source, seen };
}

it("reads each part filtered to the user with the owner's token, against Twitch's fixed origin", async () => {
  const { source, seen } = helix({
    users: {
      body: {
        data: [
          {
            id: "3003",
            login: "viewer",
            display_name: "Viewer",
            profile_image_url: "https://static-cdn.jtvnw.net/jtv_user_pictures/v-300x300.png",
            broadcaster_type: "",
            created_at: "2020-03-03T10:00:00Z",
          },
        ],
      },
    },
    "channels/followers": {
      body: { data: [{ user_id: "3003", followed_at: "2024-03-03T10:00:00Z" }], total: 9 },
    },
    subscriptions: {
      body: {
        data: [
          {
            broadcaster_id: "1001",
            user_id: "3003",
            tier: "2000",
            is_gift: true,
            gifter_id: "274598607",
            gifter_login: "ananonymousgifter",
            gifter_name: "AnAnonymousGifter",
          },
        ],
      },
    },
    "moderation/moderators": { body: { data: [] } },
    "channels/vips": { body: { data: [{ user_id: "3003" }] } },
    "moderation/banned": {
      body: {
        data: [
          {
            user_id: "3003",
            expires_at: "2026-11-10T12:08:00Z",
            created_at: "2026-11-10T11:58:00Z",
            reason: "",
            moderator_name: "CrewMod",
          },
        ],
      },
    },
  });
  expect(await source.profile(owner, viewerId)).toEqual({
    ok: true,
    value: {
      login: "viewer",
      displayName: "Viewer",
      profileImageUrl: "https://static-cdn.jtvnw.net/jtv_user_pictures/v-300x300.png",
      createdAt: "2020-03-03T10:00:00Z",
      broadcasterType: "none",
    },
  });
  expect(await source.follow(owner, twitchUserIdSchema.parse("4004"), viewerId)).toEqual({
    ok: true,
    value: { kind: "following", since: "2024-03-03T10:00:00Z" },
  });
  expect(await source.subscription(owner, viewerId)).toEqual({
    ok: true,
    value: { tier: "tier_2", gifter: { kind: "anonymous" } },
  });
  expect(await source.moderator(owner, viewerId)).toEqual({ ok: true, value: false });
  expect(await source.vip(owner, viewerId)).toEqual({ ok: true, value: true });
  expect(await source.ban(owner, viewerId)).toEqual({
    ok: true,
    value: {
      kind: "timed_out",
      since: "2026-11-10T11:58:00Z",
      until: "2026-11-10T12:08:00Z",
      reason: null,
      moderator: "CrewMod",
    },
  });
  expect(seen.map((request) => request.url)).toEqual([
    "/helix/users?id=3003",
    "/helix/channels/followers?broadcaster_id=4004&user_id=3003",
    "/helix/subscriptions?broadcaster_id=1001&user_id=3003",
    "/helix/moderation/moderators?broadcaster_id=1001&user_id=3003",
    "/helix/channels/vips?broadcaster_id=1001&user_id=3003",
    "/helix/moderation/banned?broadcaster_id=1001&user_id=3003",
  ]);
  expect(new Set(seen.map((request) => `${request.auth} ${request.client}`))).toEqual(
    new Set(["Bearer owner-token public-client"]),
  );
});

it("reports empty answers as no record, and refusals, rate limits and odd answers as errors", async () => {
  const empty = helix({
    users: { body: { data: [] } },
    "channels/followers": { body: { data: [], total: 3 } },
    subscriptions: { body: { data: [] } },
    "moderation/banned": { body: { data: [] } },
  });
  expect(await empty.source.profile(owner, viewerId)).toEqual({ ok: true, value: null });
  expect(await empty.source.follow(owner, ownerId, viewerId)).toEqual({
    ok: true,
    value: { kind: "not_following" },
  });
  expect(await empty.source.subscription(owner, viewerId)).toEqual({ ok: true, value: null });
  expect(await empty.source.ban(owner, viewerId)).toEqual({ ok: true, value: { kind: "none" } });

  const failing = helix({
    users: {
      body: {
        data: [
          {
            id: "9999",
            login: "someone",
            display_name: "Someone",
            profile_image_url: "https://evil.example/a.png",
            broadcaster_type: "partner",
            created_at: "2020-03-03T10:00:00Z",
          },
        ],
      },
    },
    "channels/followers": { status: 401, body: {} },
    "channels/vips": { status: 429, body: {} },
    "moderation/moderators": { body: { nonsense: true } },
  });
  expect(await failing.source.profile(owner, viewerId)).toMatchObject({
    ok: false,
    error: { code: "request_failed" },
  });
  expect(await failing.source.follow(owner, ownerId, viewerId)).toMatchObject({
    ok: false,
    error: { code: "access_denied" },
  });
  expect(await failing.source.vip(owner, viewerId)).toMatchObject({
    ok: false,
    error: { code: "twitch_rate_limited" },
  });
  expect(await failing.source.moderator(owner, viewerId)).toMatchObject({
    ok: false,
    error: { code: "request_failed" },
  });
});

it("keeps only Twitch-hosted profile images", async () => {
  const { source } = helix({
    users: {
      body: {
        data: [
          {
            id: "3003",
            login: "viewer",
            display_name: "Viewer",
            profile_image_url: "https://evil.example/a.png",
            broadcaster_type: "partner",
            created_at: "2020-03-03T10:00:00Z",
          },
        ],
      },
    },
  });
  expect(await source.profile(owner, viewerId)).toMatchObject({
    ok: true,
    value: { profileImageUrl: null, broadcasterType: "partner" },
  });
});

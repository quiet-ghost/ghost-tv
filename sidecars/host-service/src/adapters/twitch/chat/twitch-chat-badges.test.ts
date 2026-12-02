import { expect, it } from "bun:test";
import { createTwitchBadgeSource } from "./twitch-chat-badges";
import {
  createTwitchBadgeService,
  TwitchChatBadges,
} from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const actor = twitchUserIdSchema.parse("101");
const channel = twitchUserIdSchema.parse("202");
const account: TwitchAuthorizedAccount = {
  identity: {
    userId: actor,
    actor: LedgerActor.owner,
    login: "ghost",
    scopes: [],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "fixture-ghost", refreshToken: "fixture-refresh" },
  account: {
    userId: actor,
    login: "ghost",
    scopes: [],
    expiresAt: 3600000,
    validatedAt: 0,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
it("loads actual badge versions as the actor, lets channel art override globals, and shares cached public metadata", async () => {
  const requests: Request[] = [];
  const source = createTwitchBadgeSource(async (request) => {
    const input = new Request(request);
    requests.push(input);
    expect(input.headers.get("Authorization")).toBe("Bearer fixture-ghost");
    const local = new URL(input.url).searchParams.get("broadcaster_id") === channel;
    return Response.json({
      data: [
        {
          set_id: "subscriber",
          versions: [
            {
              id: "12",
              title: local ? "1-Year Subscriber" : "Subscriber",
              image_url_2x: `https://static-cdn.jtvnw.net/badges/v1/${local ? "channel" : "global"}/2`,
            },
          ],
        },
      ],
    });
  }, "fixture-app");
  const service = createTwitchBadgeService(
    source,
    { authorize: () => LedgerResult.ok(undefined) },
    () => 0,
  );
  const [first, concurrent] = await Promise.all([
    service.catalogue(account, channel),
    service.catalogue(account, channel),
  ]);
  expect(first).toEqual(concurrent);
  if (!first.ok) throw new Error(first.error.message);
  expect(first.value.badges[0]).toMatchObject({
    setId: "subscriber",
    version: "12",
    title: "1-Year Subscriber",
    imageUrl: "https://static-cdn.jtvnw.net/badges/v1/channel/2",
  });
  expect(first.value.unavailable).toEqual([]);
  expect(
    TwitchChatBadges.key(first.value.badges[0] ?? { setId: "missing", version: "missing" }),
  ).toBe("subscriber/12");
  await service.catalogue(account, channel);
  expect(requests).toHaveLength(2);
});

it("rejects off-CDN artwork without breaking chat metadata and caps response bodies", async () => {
  const bad = createTwitchBadgeSource(
    async () =>
      Response.json({
        data: [
          {
            set_id: "moderator",
            versions: [
              { id: "1", title: "Moderator", image_url_2x: "https://attacker.example/mod.png" },
            ],
          },
        ],
      }),
    "fixture",
  );
  expect((await bad.load(account, null)).ok).toBe(false);
  const catalogue = await createTwitchBadgeService(
    bad,
    { authorize: () => LedgerResult.ok(undefined) },
    () => 0,
  ).catalogue(account, channel);
  expect(catalogue).toEqual({
    ok: true,
    value: { badges: [], unavailable: ["global", "channel"] },
  });
  const huge = createTwitchBadgeSource(
    async () => new Response("x".repeat(4 * 1024 * 1024 + 1)),
    "fixture",
  );
  expect((await huge.load(account, null)).ok).toBe(false);
});

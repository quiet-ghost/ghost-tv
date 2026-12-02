import { expect, it } from "bun:test";
import { Hono } from "hono";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  TwitchStream,
  createOwnerStream,
  twitchStreamSnapshotSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import {
  createOwnerRewards,
  twitchRewardQueueSchema,
  twitchRewardReceiptSchema,
  twitchRewardsSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import type {
  OwnerRewards,
  TwitchRewardRead,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createOwnerStreamApi } from "./owner-stream-api";

const ownerId = twitchUserIdSchema.parse("1001");
const owner: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: TwitchStream.requestedScopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: [...TwitchStream.requestedScopes],
    expiresAt: 2_000_000_000_000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
const unavailable = () => LedgerResult.error<never>("request_failed", "Not in this test.");
const pick: TwitchRewardRead = {
  id: "pick",
  title: "Pick the next slot",
  prompt: "Name a slot",
  cost: 5000,
  backgroundColor: "#9147FF",
  enabled: true,
  paused: false,
  inStock: true,
  userInputRequired: true,
  maxPerStream: null,
  maxPerUserPerStream: null,
  globalCooldownSeconds: null,
  skipQueue: false,
};

function fixture(actor: LedgerActor, withRewards = true) {
  const writes: string[] = [];
  const rewards = createOwnerRewards({
    account: async () => LedgerResult.ok(owner),
    source: {
      rewards: async (_account, manageableOnly) =>
        LedgerResult.ok(manageableOnly ? [pick] : [{ ...pick, id: "vip", title: "VIP" }, pick]),
      redemptions: async () =>
        LedgerResult.ok({
          redemptions: [
            {
              id: "r1",
              rewardId: "pick",
              rewardTitle: "Pick the next slot",
              rewardCost: 5000,
              userLogin: "slotfan",
              userName: "SlotFan",
              input: "Wanted Dead or a Wild",
              redeemedAt: "2026-11-10T11:59:00.000Z",
            },
          ],
          cursor: null,
        }),
      create: async (_account, fields) => {
        writes.push(`create:${fields.title}`);
        return LedgerResult.ok({ ...pick, id: "new", title: fields.title });
      },
      update: async (_account, rewardId) => {
        writes.push(`update:${rewardId}`);
        return LedgerResult.ok(pick);
      },
      remove: async (_account, rewardId) => {
        writes.push(`remove:${rewardId}`);
        return LedgerResult.ok(null);
      },
      resolve: async (_account, rewardId, ids, status) => {
        writes.push(`resolve:${rewardId}:${ids.join(",")}:${status}`);
        return LedgerResult.ok([...ids]);
      },
    },
  });
  const streamDependencies: Parameters<typeof createOwnerStream>[0] = {
    source: {
      channel: async () =>
        LedgerResult.ok({
          login: "sampleviewer",
          name: "SampleViewer",
          offlineImageUrl: null,
          info: {
            title: "Saturday bonus hunt",
            category: null,
            tags: [],
            language: "en",
            labels: [],
            brandedContent: false,
          },
        }),
      live: async () => LedgerResult.ok({ kind: "offline" }),
      followers: async () => LedgerResult.ok(10),
      subscribers: async () => unavailable(),
      poll: async () => LedgerResult.ok(null),
      prediction: async () => LedgerResult.ok(null),
      ads: async () => unavailable(),
      goals: async () => LedgerResult.ok([]),
      categories: async () => LedgerResult.ok([]),
      act: async () => unavailable(),
    },
    account: async () => LedgerResult.ok(owner),
    now: () => Date.parse("2026-11-10T12:00:00Z"),
  };
  const stream = withRewards
    ? createOwnerStream({ ...streamDependencies, rewards })
    : createOwnerStream(streamDependencies);
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route("/api/stream", createOwnerStreamApi(stream));
  return { app, writes, rewards: rewards satisfies OwnerRewards };
}

const post = (body: string) => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body,
});

it("lists rewards, serves the queue on its own and in the stream snapshot, and completes redemptions", async () => {
  const f = fixture(LedgerActor.owner);
  const listed = twitchRewardsSchema.parse(
    await (await f.app.request("/api/stream/rewards")).json(),
  );
  expect(listed.rewards.map((reward) => [reward.id, reward.manageable])).toEqual([
    ["pick", true],
    ["vip", false],
  ]);
  const queue = twitchRewardQueueSchema.parse(
    await (await f.app.request("/api/stream/rewards/queue?fresh=1")).json(),
  );
  expect(queue.kind === "ready" ? queue.redemptions.map((item) => item.id) : queue).toEqual(["r1"]);
  const snapshot = twitchStreamSnapshotSchema.parse(
    await (await f.app.request("/api/stream")).json(),
  );
  expect(snapshot.rewards).toEqual(queue);

  const receipt = await f.app.request(
    "/api/stream/rewards/actions",
    post(JSON.stringify({ kind: "complete", redemptions: [{ id: "r1", rewardId: "pick" }] })),
  );
  expect(twitchRewardReceiptSchema.parse(await receipt.json()).message).toBe(
    "Completed 1 redemption.",
  );
  expect(f.writes).toEqual(["resolve:pick:r1:FULFILLED"]);
  expect(f.rewards.queue()).toEqual({ kind: "ready", redemptions: [], more: false });
});

it("creates, pauses and deletes rewards, refusing another app's reward with a way forward", async () => {
  const f = fixture(LedgerActor.owner);
  const created = await f.app.request(
    "/api/stream/rewards/actions",
    post(
      JSON.stringify({
        kind: "create",
        title: "  Hydrate  ",
        prompt: "",
        cost: 500,
        backgroundColor: "#31748F",
        enabled: true,
        userInputRequired: false,
        maxPerStream: null,
        maxPerUserPerStream: null,
        globalCooldownSeconds: 300,
        skipQueue: false,
      }),
    ),
  );
  expect(created.status).toBe(200);
  expect(
    (
      await f.app.request(
        "/api/stream/rewards/actions",
        post(JSON.stringify({ kind: "pause", rewardId: "pick", paused: true })),
      )
    ).status,
  ).toBe(200);
  expect(
    (
      await f.app.request(
        "/api/stream/rewards/actions",
        post(JSON.stringify({ kind: "delete", rewardId: "pick" })),
      )
    ).status,
  ).toBe(200);
  expect(f.writes).toEqual(["create:Hydrate", "update:pick", "remove:pick"]);

  await f.app.request("/api/stream/rewards");
  const refused = await f.app.request(
    "/api/stream/rewards/actions",
    post(JSON.stringify({ kind: "delete", rewardId: "vip" })),
  );
  expect(refused.status).toBe(403);
  expect(JSON.stringify(await refused.json())).toContain("Recreate it here to manage its queue");
  expect(f.writes).toHaveLength(3);
});

it("rejects invalid forms, members, and a service without rewards, without contacting Twitch", async () => {
  const f = fixture(LedgerActor.owner);
  for (const body of [
    JSON.stringify({ kind: "complete", redemptions: [] }),
    JSON.stringify({ kind: "create", title: "", cost: 0 }),
    JSON.stringify({ kind: "pause", rewardId: "pick", paused: true, broadcaster_id: "2002" }),
    JSON.stringify({
      kind: "refund",
      redemptions: Array.from({ length: 101 }, (_, index) => ({
        id: `r${index}`,
        rewardId: "pick",
      })),
    }),
    "not json",
  ]) {
    const response = await f.app.request("/api/stream/rewards/actions", post(body));
    expect(response.status).toBe(400);
  }
  expect(f.writes).toEqual([]);

  const member = fixture(LedgerActor.member(twitchUserIdSchema.parse("303"), ["calls"]));
  expect((await member.app.request("/api/stream/rewards")).status).toBe(403);
  expect(
    (
      await member.app.request(
        "/api/stream/rewards/actions",
        post(JSON.stringify({ kind: "delete", rewardId: "pick" })),
      )
    ).status,
  ).toBe(403);
  expect(member.writes).toEqual([]);

  const bare = fixture(LedgerActor.owner, false);
  expect((await bare.app.request("/api/stream/rewards")).status).toBe(503);
  const snapshot = twitchStreamSnapshotSchema.parse(
    await (await bare.app.request("/api/stream")).json(),
  );
  expect(snapshot.rewards.kind).toBe("unavailable");
});

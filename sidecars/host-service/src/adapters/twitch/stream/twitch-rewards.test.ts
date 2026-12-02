import { expect, it } from "bun:test";
import { z } from "zod";
import { createTwitchRewardsSource } from "./twitch-rewards";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const ownerId = twitchUserIdSchema.parse("1001");
const scopes = ["channel:manage:redemptions"];
const account: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes,
    expiresAt: 2_000_000_000_000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
const jsonSchema = z.record(z.string(), z.json());
type Seen = {
  method: string;
  path: string;
  query: URLSearchParams;
  body: z.infer<typeof jsonSchema> | null;
};

/** A fake Helix: `reply` answers each request; every request is recorded with its decoded body. */
function helix(reply: (request: Seen) => Response | Promise<Response>) {
  const seen: Seen[] = [];
  let now = Date.parse("2026-11-10T12:00:00Z");
  const source = createTwitchRewardsSource(
    async (request) => {
      expect(request.headers.get("Authorization")).toBe("Bearer owner-token");
      expect(request.headers.get("Client-Id")).toBe("client");
      const url = new URL(request.url);
      const text = await request.text();
      const entry = {
        method: request.method,
        path: url.pathname.replace("/helix/", ""),
        query: url.searchParams,
        body: text ? jsonSchema.parse(JSON.parse(text)) : null,
      };
      seen.push(entry);
      return reply(entry);
    },
    "client",
    () => now,
  );
  return {
    source,
    seen,
    advance: (ms: number) => {
      now += ms;
    },
  };
}

const helixReward = (
  id: string,
  overrides: Record<string, z.infer<ReturnType<typeof z.json>>>,
) => ({
  broadcaster_id: "1001",
  broadcaster_login: "sampleviewer",
  broadcaster_name: "SampleViewer",
  id,
  title: "Pick the next slot",
  prompt: "Name a slot",
  cost: 5000,
  image: null,
  default_image: { url_1x: "https://static-cdn.jtvnw.net/custom-reward-images/default-1.png" },
  background_color: "#9147ff",
  is_enabled: true,
  is_user_input_required: true,
  max_per_stream_setting: { is_enabled: false, max_per_stream: 0 },
  max_per_user_per_stream_setting: { is_enabled: true, max_per_user_per_stream: 2 },
  global_cooldown_setting: { is_enabled: true, global_cooldown_seconds: 300 },
  is_paused: false,
  is_in_stock: true,
  should_redemptions_skip_request_queue: false,
  redemptions_redeemed_current_stream: null,
  cooldown_expires_at: null,
  ...overrides,
});

it("reads every reward or only manageable ones, with limits that are off as none", async () => {
  const h = helix(() =>
    Response.json({
      data: [helixReward("pick", {}), helixReward("odd", { background_color: "teal" })],
    }),
  );
  const all = await h.source.rewards(account, false);
  await h.source.rewards(account, true);
  expect(h.seen.map((request) => [request.method, request.path, `${request.query}`])).toEqual([
    ["GET", "channel_points/custom_rewards", "broadcaster_id=1001&only_manageable_rewards=false"],
    ["GET", "channel_points/custom_rewards", "broadcaster_id=1001&only_manageable_rewards=true"],
  ]);
  if (!all.ok) throw new Error(all.error.message);
  expect(all.value[0]).toEqual({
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
    maxPerUserPerStream: 2,
    globalCooldownSeconds: 300,
    skipQueue: false,
  });
  expect(all.value[1]?.backgroundColor).toBe("#9147FF");
});

it("reads a reward's pending redemptions a page at a time, newest first", async () => {
  const h = helix(({ query }) =>
    Response.json({
      data:
        query.get("after") === "page-2"
          ? []
          : [
              {
                broadcaster_id: "1001",
                id: "r1",
                user_id: "2002",
                user_login: "slotfan",
                user_name: "SlotFan",
                user_input: "  Wanted Dead or a Wild  ",
                status: "UNFULFILLED",
                redeemed_at: "2026-11-10T11:59:00.123456Z",
                reward: { id: "pick", title: "Pick the next slot", prompt: "", cost: 5000 },
              },
            ],
      pagination: { cursor: "page-2" },
    }),
  );
  const first = await h.source.redemptions(account, "pick", null);
  const second = await h.source.redemptions(account, "pick", "page-2");
  expect(`${h.seen[0]?.query}`).toBe(
    "broadcaster_id=1001&reward_id=pick&status=UNFULFILLED&sort=NEWEST&first=50",
  );
  expect(h.seen[1]?.query.get("after")).toBe("page-2");
  expect(first).toEqual({
    ok: true,
    value: {
      redemptions: [
        {
          id: "r1",
          rewardId: "pick",
          rewardTitle: "Pick the next slot",
          rewardCost: 5000,
          userLogin: "slotfan",
          userName: "SlotFan",
          input: "Wanted Dead or a Wild",
          redeemedAt: "2026-11-10T11:59:00.123Z",
        },
      ],
      cursor: "page-2",
    },
  });
  // An empty page ends the queue even when Twitch still sends a cursor.
  expect(second.ok ? second.value.cursor : "failed").toBeNull();
});

it("creates, edits, pauses and deletes rewards with Helix's field names", async () => {
  const h = helix(({ method }) =>
    method === "DELETE"
      ? new Response(null, { status: 204 })
      : Response.json({ data: [helixReward("new", { title: "Hydrate" })] }),
  );
  const created = await h.source.create(account, {
    title: "Hydrate",
    prompt: "Drink some water",
    cost: 500,
    backgroundColor: "#31748F",
    enabled: true,
    userInputRequired: false,
    maxPerStream: null,
    maxPerUserPerStream: 1,
    globalCooldownSeconds: null,
    skipQueue: true,
  });
  expect(created.ok ? created.value.title : null).toBe("Hydrate");
  await h.source.update(account, "new", { paused: true });
  expect((await h.source.remove(account, "new")).ok).toBe(true);
  expect(h.seen.map((request) => [request.method, `${request.query}`, request.body])).toEqual([
    [
      "POST",
      "broadcaster_id=1001",
      {
        title: "Hydrate",
        prompt: "Drink some water",
        cost: 500,
        background_color: "#31748F",
        is_enabled: true,
        is_user_input_required: false,
        should_redemptions_skip_request_queue: true,
        is_max_per_stream_enabled: false,
        is_max_per_user_per_stream_enabled: true,
        max_per_user_per_stream: 1,
        is_global_cooldown_enabled: false,
      },
    ],
    ["PATCH", "broadcaster_id=1001&id=new", { is_paused: true }],
    ["DELETE", "broadcaster_id=1001&id=new", null],
  ]);
});

it("fulfils several redemptions of one reward in one request", async () => {
  const h = helix(() => Response.json({ data: [{ id: "r1" }, { id: "r2" }] }));
  const result = await h.source.resolve(account, "pick", ["r1", "r2"], "CANCELED");
  expect(result).toEqual({ ok: true, value: ["r1", "r2"] });
  expect(h.seen[0]?.method).toBe("PATCH");
  expect(h.seen[0]?.path).toBe("channel_points/custom_rewards/redemptions");
  expect(h.seen[0]?.query.getAll("id")).toEqual(["r1", "r2"]);
  expect(h.seen[0]?.body).toEqual({ status: "CANCELED" });
});

it("explains refusals, never resends an unconfirmed write, and honours rate limits", async () => {
  let status = 403;
  const h = helix(() =>
    status === 429
      ? new Response(null, {
          status: 429,
          headers: { "Ratelimit-Remaining": "0", "Ratelimit-Reset": "1762776030" },
        })
      : Response.json(
          {
            error: "Forbidden",
            status,
            message:
              status === 403
                ? "The ID in the Client-Id header must match the client ID used to create the custom reward."
                : "Server error",
          },
          { status },
        ),
  );
  const outside = await h.source.update(account, "vip", { paused: true });
  expect(outside.ok ? null : outside.error.message).toContain(
    "created outside ghost-stream, and only the app that created it can change it or its queue. Recreate it here",
  );
  status = 404;
  const gone = await h.source.resolve(account, "pick", ["r1"], "FULFILLED");
  expect(gone.ok ? null : gone.error.code).toBe("not_found");
  status = 500;
  const unknown = await h.source.resolve(account, "pick", ["r1"], "FULFILLED");
  expect(unknown.ok ? null : unknown.error.message).toContain("It may still have happened");
  expect(h.seen).toHaveLength(3);
  status = 429;
  const limited = await h.source.remove(account, "pick");
  expect(limited.ok ? null : limited.error.code).toBe("twitch_rate_limited");
  // The exhausted bucket blocks the next request until Twitch's reset, without sending it.
  const blocked = await h.source.rewards(account, true);
  expect(blocked.ok ? null : blocked.error.message).toContain("was not read");
  expect(h.seen).toHaveLength(4);
  h.advance(60_000);
  status = 403;
  await h.source.rewards(account, true);
  expect(h.seen).toHaveLength(5);
});

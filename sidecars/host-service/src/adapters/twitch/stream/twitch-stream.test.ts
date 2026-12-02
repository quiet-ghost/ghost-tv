import { expect, it } from "bun:test";
import { z } from "zod";
import { createTwitchStreamSource } from "./twitch-stream";
import { TwitchStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { TwitchStreamCommand } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const ownerId = twitchUserIdSchema.parse("1001");
const account: TwitchAuthorizedAccount = {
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
  const source = createTwitchStreamSource(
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

it("reads the owner's channel, live status, polls, predictions and ad schedule from Helix", async () => {
  const h = helix(({ path }) => {
    switch (path) {
      case "channels":
        return Response.json({
          data: [
            {
              broadcaster_id: "1001",
              broadcaster_login: "sampleviewer",
              broadcaster_name: "SampleViewer",
              broadcaster_language: "en",
              game_id: "498566",
              game_name: "Slots",
              title: "Saturday bonus hunt",
              delay: 0,
              tags: ["English", "Slots"],
              content_classification_labels: ["Gambling", "MatureGame"],
              is_branded_content: true,
            },
          ],
        });
      case "streams":
        return Response.json({
          data: [
            {
              user_id: "1001",
              viewer_count: 128,
              started_at: "2026-11-10T10:30:00Z",
              thumbnail_url:
                "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-{width}x{height}.jpg",
            },
          ],
        });
      case "polls":
        return Response.json({
          data: [
            {
              id: "poll-1",
              title: "Next slot?",
              status: "ACTIVE",
              choices: [
                { id: "a", title: "Gates", votes: 12 },
                { id: "b", title: "Sugar", votes: 7 },
              ],
              duration: 120,
              started_at: "2026-11-10T11:59:00Z",
              ended_at: null,
            },
          ],
        });
      case "predictions":
        return Response.json({
          data: [
            {
              id: "prediction-1",
              title: "Bonus pays 100x?",
              status: "LOCKED",
              winning_outcome_id: null,
              outcomes: [
                { id: "yes", title: "Yes", color: "BLUE", users: 3, channel_points: 500 },
                { id: "no", title: "No", color: "PINK", users: 5, channel_points: 900 },
              ],
              prediction_window: 120,
              created_at: "2026-11-10T11:50:00Z",
              locked_at: "2026-11-10T11:52:00Z",
              ended_at: null,
            },
          ],
        });
      case "channels/ads":
        // Twitch documents RFC 3339 here but sends epoch seconds; zero means none.
        return Response.json({
          data: [
            {
              next_ad_at: 1794312000,
              last_ad_at: "2026-11-10T11:30:00Z",
              duration: 90,
              preroll_free_time: 600,
              snooze_count: 2,
              snooze_refresh_at: 0,
            },
          ],
        });
      case "users":
        return Response.json({
          data: [
            {
              id: "1001",
              offline_image_url:
                "https://static-cdn.jtvnw.net/jtv_user_pictures/sampleviewer-channel_offline_image-1920x1080.png",
            },
          ],
        });
      case "goals":
        return Response.json({
          data: [
            {
              id: "goal-2",
              broadcaster_id: "1001",
              type: "subscription_count",
              description: "",
              current_amount: 42,
              target_amount: 50,
              created_at: "2026-11-09T10:00:00Z",
            },
            {
              id: "goal-1",
              broadcaster_id: "1001",
              type: "follower",
              description: "Road to 10k",
              current_amount: 5120,
              target_amount: 10000,
              created_at: "2026-11-01T10:00:00Z",
            },
            {
              id: "goal-3",
              broadcaster_id: "1001",
              type: "a_new_kind",
              description: "Over the top",
              current_amount: 12,
              target_amount: 10,
              created_at: "2026-11-10T10:00:00Z",
            },
          ],
        });
      default:
        return Response.json({ total: 5120, points: 3 });
    }
  });
  const channel = await h.source.channel(account);
  expect(channel).toEqual({
    ok: true,
    value: {
      login: "sampleviewer",
      name: "SampleViewer",
      info: {
        title: "Saturday bonus hunt",
        category: { id: "498566", name: "Slots" },
        tags: ["English", "Slots"],
        language: "en",
        labels: ["Gambling"],
        brandedContent: true,
      },
      offlineImageUrl:
        "https://static-cdn.jtvnw.net/jtv_user_pictures/sampleviewer-channel_offline_image-1920x1080.png",
    },
  });
  expect(h.seen.find((request) => request.path === "users")?.query.get("id")).toBe("1001");
  expect(await h.source.goals(account)).toEqual({
    ok: true,
    value: [
      {
        id: "goal-1",
        type: "follower",
        label: "Follower goal",
        description: "Road to 10k",
        current: 5120,
        target: 10000,
        progress: "5,120 / 10,000 followers",
        percent: "51%",
        fraction: 0.512,
        startedAt: "2026-11-01T10:00:00.000Z",
      },
      {
        id: "goal-2",
        type: "subscription_count",
        label: "Subscriber goal",
        description: "Subscriber goal",
        current: 42,
        target: 50,
        progress: "42 / 50 subs",
        percent: "84%",
        fraction: 0.84,
        startedAt: "2026-11-09T10:00:00.000Z",
      },
      {
        id: "goal-3",
        type: "other",
        label: "Goal",
        description: "Over the top",
        current: 12,
        target: 10,
        progress: "12 / 10",
        percent: "100%",
        fraction: 1,
        startedAt: "2026-11-10T10:00:00.000Z",
      },
    ],
  });
  expect(await h.source.live(account)).toEqual({
    ok: true,
    value: {
      kind: "live",
      viewers: 128,
      startedAt: "2026-11-10T10:30:00Z",
      thumbnailUrl: "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-320x180.jpg",
      previewUrl: "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-640x360.jpg",
    },
  });
  expect(await h.source.followers(account)).toEqual({ ok: true, value: 5120 });
  expect(await h.source.poll(account)).toMatchObject({
    ok: true,
    value: { id: "poll-1", durationSeconds: 120, choices: [{ votes: 12 }, { votes: 7 }] },
  });
  expect(await h.source.prediction(account)).toMatchObject({
    ok: true,
    value: { status: "LOCKED", outcomes: [{ points: 500 }, { points: 900 }] },
  });
  expect(await h.source.ads(account)).toEqual({
    ok: true,
    value: {
      nextAdAt: "2026-11-10T12:00:00.000Z",
      lastAdAt: "2026-11-10T11:30:00.000Z",
      durationSeconds: 90,
      prerollFreeSeconds: 600,
      snoozeCount: 2,
      snoozeRefreshAt: null,
    },
  });
  expect(h.seen.every((request) => request.method === "GET")).toBe(true);
  expect(h.seen.find((request) => request.path === "polls")?.query.get("broadcaster_id")).toBe(
    "1001",
  );
});

it("saves stream info with every label stated and an empty category cleared", async () => {
  const h = helix(() => new Response(null, { status: 204 }));
  const result = await h.source.act(account, {
    kind: "update",
    title: "Sunday slots",
    categoryId: null,
    tags: ["English"],
    language: "en",
    labels: ["Gambling", "ProfanityVulgarity"],
    brandedContent: false,
  });
  expect(result).toEqual({
    ok: true,
    value: { message: "Stream info saved on Twitch.", url: null },
  });
  expect(h.seen).toHaveLength(1);
  const [request] = h.seen;
  expect(request?.method).toBe("PATCH");
  expect(request?.path).toBe("channels");
  expect(request?.query.get("broadcaster_id")).toBe("1001");
  expect(request?.body).toMatchObject({
    title: "Sunday slots",
    game_id: "",
    broadcaster_language: "en",
    tags: ["English"],
    is_branded_content: false,
  });
  expect(request?.body?.["content_classification_labels"]).toEqual([
    { id: "DebatedSocialIssuesAndPolitics", is_enabled: false },
    { id: "DrugsIntoxication", is_enabled: false },
    { id: "SexualThemes", is_enabled: false },
    { id: "ViolentGraphic", is_enabled: false },
    { id: "Gambling", is_enabled: true },
    { id: "ProfanityVulgarity", is_enabled: true },
  ]);
});

it("builds polls, predictions, ads, raids, shoutouts, markers and clips as Helix documents them", async () => {
  const h = helix(({ path }) => {
    if (path === "users")
      return Response.json({ data: [{ id: "2002", login: "friend", display_name: "Friend" }] });
    if (path === "channels/commercial")
      return Response.json({ data: [{ length: 90, message: "", retry_after: 480 }] });
    if (path === "streams/markers")
      return Response.json({ data: [{ id: "m", position_seconds: 3725, description: "" }] });
    if (path === "clips")
      return Response.json(
        { data: [{ id: "Clip1", edit_url: "https://clips.twitch.tv/Clip1/edit" }] },
        { status: 202 },
      );
    if (path === "channels/ads/schedule/snooze")
      return Response.json({ data: [{ snooze_count: 1, snooze_refresh_at: 0, next_ad_at: 0 }] });
    if (path === "raids" || path === "polls" || path === "predictions")
      return Response.json({ data: [{}] });
    return new Response(null, { status: 204 });
  });
  const receipts = [];
  const commands: TwitchStreamCommand[] = [
    { kind: "poll", title: "Next slot?", choices: ["Gates", "Sugar"], durationSeconds: 60 },
    { kind: "end_poll", pollId: "poll-1", show: false },
    { kind: "prediction", title: "100x?", outcomes: ["Yes", "No"], windowSeconds: 120 },
    { kind: "resolve_prediction", predictionId: "p-1", outcomeId: "yes" },
    { kind: "commercial", lengthSeconds: 90 },
    { kind: "snooze_ad" },
    { kind: "raid", login: "Friend" },
    { kind: "shoutout", login: "friend" },
    { kind: "marker", description: "Max win" },
    { kind: "clip" },
  ];
  for (const command of commands) {
    const receipt = await h.source.act(account, command);
    if (!receipt.ok) throw new Error(receipt.error.message);
    receipts.push(receipt.value);
  }
  const requests = h.seen.map((request) => ({
    method: request.method,
    path: request.path,
    query: Object.fromEntries(request.query),
    body: request.body,
  }));
  expect(requests).toEqual([
    {
      method: "POST",
      path: "polls",
      query: {},
      body: {
        broadcaster_id: "1001",
        title: "Next slot?",
        choices: [{ title: "Gates" }, { title: "Sugar" }],
        duration: 60,
      },
    },
    {
      method: "PATCH",
      path: "polls",
      query: {},
      body: { broadcaster_id: "1001", id: "poll-1", status: "ARCHIVED" },
    },
    {
      method: "POST",
      path: "predictions",
      query: {},
      body: {
        broadcaster_id: "1001",
        title: "100x?",
        outcomes: [{ title: "Yes" }, { title: "No" }],
        prediction_window: 120,
      },
    },
    {
      method: "PATCH",
      path: "predictions",
      query: {},
      body: { broadcaster_id: "1001", id: "p-1", status: "RESOLVED", winning_outcome_id: "yes" },
    },
    {
      method: "POST",
      path: "channels/commercial",
      query: {},
      body: { broadcaster_id: "1001", length: 90 },
    },
    {
      method: "POST",
      path: "channels/ads/schedule/snooze",
      query: { broadcaster_id: "1001" },
      body: null,
    },
    { method: "GET", path: "users", query: { login: "friend" }, body: null },
    {
      method: "POST",
      path: "raids",
      query: { from_broadcaster_id: "1001", to_broadcaster_id: "2002" },
      body: null,
    },
    { method: "GET", path: "users", query: { login: "friend" }, body: null },
    {
      method: "POST",
      path: "chat/shoutouts",
      query: { from_broadcaster_id: "1001", to_broadcaster_id: "2002", moderator_id: "1001" },
      body: null,
    },
    {
      method: "POST",
      path: "streams/markers",
      query: {},
      body: { user_id: "1001", description: "Max win" },
    },
    { method: "POST", path: "clips", query: { broadcaster_id: "1001" }, body: null },
  ]);
  expect(receipts[4]?.message).toBe(
    "A 90-second ad break started. The next one can run in 480 seconds.",
  );
  expect(receipts[8]?.message).toBe("Marker added at 1:02:05.");
  expect(receipts[9]?.url).toBe("https://clips.twitch.tv/Clip1/edit");
});

it("reports an unanswered write as unknown and never sends it again", async () => {
  const h = helix(() => {
    throw new Error("connection reset");
  });
  const result = await h.source.act(account, { kind: "commercial", lengthSeconds: 30 });
  expect(result).toEqual({
    ok: false,
    error: {
      code: "request_failed",
      message:
        "Twitch did not confirm the ad break. It may still have happened: check your channel before trying again. Nothing was retried.",
    },
  });
  expect(h.seen).toHaveLength(1);
});

it("passes on Twitch's reason for a refusal, and names the permission for a 401", async () => {
  const h = helix(({ path }) =>
    path === "channels/commercial"
      ? Response.json(
          { error: "Bad Request", status: 400, message: "The broadcaster is not live." },
          { status: 400 },
        )
      : Response.json(
          { error: "Unauthorized", status: 401, message: "Missing scope: channel:manage:polls" },
          { status: 401 },
        ),
  );
  expect(await h.source.act(account, { kind: "commercial", lengthSeconds: 30 })).toEqual({
    ok: false,
    error: {
      code: "invalid_input",
      message: "Twitch refused the ad break: The broadcaster is not live. Nothing changed.",
    },
  });
  const poll = await h.source.act(account, {
    kind: "end_poll",
    pollId: "poll-1",
    show: true,
  });
  expect(poll.ok || poll.error.message).toBe(
    "Twitch refused ending the poll: Missing scope: channel:manage:polls. Sign in again to grant polls; nothing changed.",
  );
});

it("honors Twitch's rate-limit headers before sending anything else", async () => {
  let limited = true;
  const h = helix(() =>
    limited
      ? new Response(null, {
          status: 429,
          headers: { "Ratelimit-Remaining": "0", "Ratelimit-Reset": "1794312030" },
        })
      : Response.json({ total: 1 }),
  );
  const first = await h.source.act(account, { kind: "clip" });
  expect(first.ok || first.error).toEqual({
    code: "twitch_rate_limited",
    message:
      "Twitch refused the clip at its rate limit. Try again in 30 seconds; nothing was retried.",
  });
  limited = false;
  const blocked = await h.source.followers(account);
  expect(blocked.ok || blocked.error.code).toBe("twitch_rate_limited");
  expect(h.seen).toHaveLength(1);
  h.advance(30_000);
  expect(await h.source.followers(account)).toEqual({ ok: true, value: 1 });

  // A successful reply that empties the bucket also holds later requests until its reset.
  const drained = helix(() =>
    Response.json(
      { total: 7 },
      { headers: { "Ratelimit-Remaining": "0", "Ratelimit-Reset": "1794312010" } },
    ),
  );
  expect(await drained.source.followers(account)).toEqual({ ok: true, value: 7 });
  const held = await drained.source.followers(account);
  expect(held.ok || held.error.code).toBe("twitch_rate_limited");
  expect(drained.seen).toHaveLength(1);
});

it("raids and shouts out only channels that exist", async () => {
  const h = helix(() => Response.json({ data: [] }));
  const raid = await h.source.act(account, { kind: "raid", login: "nobody_here" });
  expect(raid.ok || raid.error).toEqual({
    code: "not_found",
    message: "No Twitch channel is named @nobody_here. Check the spelling; nothing was sent.",
  });
  expect(h.seen.map((request) => request.path)).toEqual(["users"]);
});

it("searches categories and keeps clip links on Twitch", async () => {
  const h = helix(({ path }) =>
    path === "search/categories"
      ? Response.json({
          data: [
            { id: "498566", name: "Slots", box_art_url: "https://static-cdn.jtvnw.net/x.jpg" },
          ],
        })
      : Response.json(
          { data: [{ id: "Clip1", edit_url: "https://evil.example/edit" }] },
          { status: 202 },
        ),
  );
  expect(await h.source.categories(account, "slots")).toEqual({
    ok: true,
    value: [{ id: "498566", name: "Slots" }],
  });
  expect(h.seen[0]?.query.get("query")).toBe("slots");
  const clip = await h.source.act(account, { kind: "clip" });
  expect(clip.ok && clip.value.url).toBeNull();
});

it("reads the channel without an offline image when Twitch has none or names another host", async () => {
  for (const offline of ["", "https://evil.example/offline.png"]) {
    const h = helix(({ path }) =>
      path === "users"
        ? Response.json({ data: [{ offline_image_url: offline }] })
        : Response.json({
            data: [
              {
                broadcaster_login: "sampleviewer",
                broadcaster_name: "SampleViewer",
                broadcaster_language: "en",
                game_id: "",
                game_name: "",
                title: "Just chatting",
              },
            ],
          }),
    );
    expect(await h.source.channel(account)).toMatchObject({
      ok: true,
      value: { offlineImageUrl: null },
    });
  }
  // A failed offline-image read never hides the channel.
  const failing = helix(({ path }) =>
    path === "users"
      ? new Response(null, { status: 500 })
      : Response.json({
          data: [
            {
              broadcaster_login: "sampleviewer",
              broadcaster_name: "SampleViewer",
              broadcaster_language: "en",
              game_id: "",
              game_name: "",
              title: "Just chatting",
            },
          ],
        }),
  );
  expect(await failing.source.channel(account)).toMatchObject({
    ok: true,
    value: { login: "sampleviewer", offlineImageUrl: null },
  });
});

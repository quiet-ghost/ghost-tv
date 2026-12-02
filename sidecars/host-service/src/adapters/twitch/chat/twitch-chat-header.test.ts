import { expect, it } from "bun:test";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createTwitchChatHeaderSource } from "./twitch-chat-header";

const id = (value: string) => twitchUserIdSchema.parse(value);
const owner = id("1001");
const account = (scopes: string[]): TwitchAuthorizedAccount => ({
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
    userId: owner,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
});

/** A fake Helix answering by path, recording each request. */
function helix(answers: Record<string, () => Response>) {
  const requests: URL[] = [];
  const fetcher = async (request: Request) => {
    const url = new URL(request.url);
    requests.push(url);
    expect(request.headers.get("Authorization")).toBe("Bearer owner-token");
    expect(request.headers.get("Client-Id")).toBe("public-client");
    const answer = answers[url.pathname.replace("/helix/", "")];
    return answer ? answer() : new Response("{}", { status: 404 });
  };
  return { requests, source: createTwitchChatHeaderSource(fetcher, "public-client") };
}

it("reads live streams and avatars for the given channels only", async () => {
  const { requests, source } = helix({
    streams: () =>
      Response.json({
        data: [
          {
            user_id: "7001",
            type: "live",
            viewer_count: 12,
            started_at: "2026-11-13T10:00:00Z",
            title: "Hunt",
            game_name: "Slots",
          },
          {
            user_id: "9999",
            type: "live",
            viewer_count: 1,
            started_at: "2026-11-13T10:00:00Z",
            title: "Someone else",
            game_name: "",
          },
        ],
      }),
    users: () =>
      Response.json({
        data: [
          { id: "7001", profile_image_url: "https://static-cdn.jtvnw.net/a.png" },
          { id: "1001", profile_image_url: "" },
        ],
      }),
  });
  const live = await source.streams(account([]), [owner, id("7001")]);
  expect(live.ok && [...live.value.keys()]).toEqual([id("7001")]);
  expect(requests[0]?.searchParams.getAll("user_id")).toEqual(["1001", "7001"]);
  const avatars = await source.avatars(account([]), [owner, id("7001")]);
  expect(avatars.ok && [...avatars.value]).toEqual([
    [id("7001"), "https://static-cdn.jtvnw.net/a.png"],
  ]);
  expect(requests[1]?.searchParams.getAll("id")).toEqual(["1001", "7001"]);
});

it("reads public chat modes without a moderator ID", async () => {
  const { requests, source } = helix({
    "chat/settings": () =>
      Response.json({
        data: [
          {
            broadcaster_id: "7001",
            slow_mode: true,
            slow_mode_wait_time: 30,
            follower_mode: true,
            follower_mode_duration: 0,
            subscriber_mode: false,
            emote_mode: false,
            unique_chat_mode: true,
          },
        ],
      }),
  });
  const modes = await source.modes(account([]), id("7001"));
  expect(modes.ok && modes.value).toEqual({
    channelId: id("7001"),
    slowSeconds: 30,
    followerMinutes: 0,
    subscribers: false,
    emotes: false,
    unique: true,
  });
  expect(requests[0]?.searchParams.has("moderator_id")).toBe(false);
});

it("reads chatters only with the scope, as the owner, and reports Twitch's refusal", async () => {
  let status = 200;
  const { requests, source } = helix({
    "chat/chatters": () =>
      status === 200
        ? Response.json({
            data: [{ user_id: "3003", user_login: "viewer", user_name: "Viewer" }],
            pagination: { cursor: "next" },
            total: 1200,
          })
        : new Response("{}", { status }),
  });
  const missing = await source.chatters(account([]), id("7001"), null);
  expect(!missing.ok && missing.error.code).toBe("access_denied");
  expect(requests).toHaveLength(0);
  const page = await source.chatters(account(["moderator:read:chatters"]), id("7001"), "c1");
  expect(page.ok && page.value).toEqual({
    total: 1200,
    cursor: "next",
    chatters: [{ userId: id("3003"), login: "viewer", name: "Viewer" }],
  });
  expect(Object.fromEntries(requests[0]?.searchParams ?? [])).toEqual({
    broadcaster_id: "7001",
    moderator_id: "1001",
    first: "1000",
    after: "c1",
  });
  status = 403;
  const refused = await source.chatters(account(["moderator:read:chatters"]), id("7001"), null);
  expect(!refused.ok && refused.error.code).toBe("access_denied");
  status = 429;
  const limited = await source.chatters(account(["moderator:read:chatters"]), id("7001"), null);
  expect(!limited.ok && limited.error.code).toBe("twitch_rate_limited");
});

it("pages the owner's moderator list to its bound", async () => {
  let pages = 0;
  const { requests, source } = helix({
    "moderation/moderators": () => {
      pages++;
      return Response.json({
        data: [{ user_id: String(5000 + pages) }],
        pagination: { cursor: "more" },
      });
    },
  });
  const mods = await source.roleList(account([]), "moderators");
  expect(mods.ok && mods.value.size).toBe(5);
  expect(requests.every((url) => url.searchParams.get("broadcaster_id") === "1001")).toBe(true);
});

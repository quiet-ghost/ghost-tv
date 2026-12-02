import { expect, it } from "bun:test";
import type { z } from "zod";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type {
  TwitchChatEvent,
  TwitchChatMessage,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { twitchChatFrameSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat-frame.ts";
import { twitchBadgeCatalogueSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import { createOwnerTwitchRuntime } from "../../server/owner-twitch-runtime";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import type { ChatChannel } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import {
  chatChannelSchema,
  chatWorkspaceLimits,
} from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { chatEventSubBudget } from "@ghost-stream/domain/twitch/chat/chat-reader-plan.ts";
import {
  ownerChatChannelSchema,
  ownerChatMonitoredSchema,
} from "@ghost-stream/domain/host/owner-chat.ts";
import {
  chatLogPageSchema,
  chatLogStatusSchema,
  chatHistoryPageSchema,
} from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import {
  ownerChatModesSchema,
  ownerChatStatusSchema,
  ownerChattersPageSchema,
} from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import {
  TwitchUserCard,
  twitchUserCardSchema,
} from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";
import {
  ChatPreferences,
  chatLoggingSchema,
  chatPreferencesRecordSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { chatPreferencesInputSchema } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { ChatEmote } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import { ownerChatEmoteSetSchema } from "@ghost-stream/domain/twitch/chat/owner-chat-emotes.ts";

const ownerId = twitchUserIdSchema.parse("1001");
const hostId = twitchUserIdSchema.parse("4004");
const now = () => new Date("2026-11-10T12:00:00Z");
const owner: TwitchAuthorizedAccount = {
  account: twitchAccountSchema.parse({
    userId: "1001",
    login: "sampleviewer",
    scopes: ["user:read:chat", "user:write:chat"],
    expiresAt: 2_000_000_000_000,
    validatedAt: 1_900_000_000_000,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  }),
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: ["user:read:chat", "user:write:chat"],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
};

/** What a fake reader (EventSub or IRC) was asked to follow, and how to push an event into it. */
type FakeReader = {
  channels: readonly string[];
  emit: ((event: TwitchChatEvent) => void) | null;
};

/** Public channels the fake Helix lookup knows, by login. */
const directory = new Map<string, ChatChannel>([
  ["sampleviewer", { userId: ownerId, login: "sampleviewer", name: "SampleViewer" }],
  ["membera", { userId: hostId, login: "membera", name: "MemberA" }],
  ...Array.from({ length: 70 }, (_, index): [string, ChatChannel] => [
    `extra${index}`,
    {
      userId: twitchUserIdSchema.parse(String(7000 + index)),
      login: `extra${index}`,
      name: `Extra${index}`,
    },
  ]),
]);

type Database = ReturnType<typeof createLocalLedger>;

/** An image emote as a provider's metadata normalizes to. */
function emote(
  provider: ChatEmote["provider"],
  scope: ChatEmote["scope"],
  code: string,
  extra: { readonly overlay?: boolean; readonly ownerId?: string } = {},
): ChatEmote {
  const host = {
    twitch: "https://static-cdn.jtvnw.net/emoticons/v2",
    "7tv": "https://cdn.7tv.app/emote",
    bttv: "https://cdn.betterttv.net/emote",
    ffz: "https://cdn.frankerfacez.com/emote",
  }[provider];
  return {
    provider,
    scope,
    id: code.toLowerCase(),
    code,
    hidden: false,
    animated: false,
    ownerId: extra.ownerId ?? null,
    render: {
      kind: "image",
      overlay: extra.overlay ?? false,
      image: {
        url: `${host}/${code}/1x.webp`,
        staticUrl: `${host}/${code}/1x_static.webp`,
        largeUrl: `${host}/${code}/2x.webp`,
        largeStaticUrl: `${host}/${code}/2x_static.webp`,
        width: 28,
        height: 28,
      },
    },
  };
}

/** Recent chat reads the fixture saw (by login), answered by `answer`; nothing leaves the test. */
type RecentFake = {
  logins: string[];
  answer: () => LedgerResult<readonly TwitchChatMessage[]>;
};

async function fixture(
  existing?: Database,
  signedIn: TwitchAuthorizedAccount = owner,
  recent: RecentFake = { logins: [], answer: () => LedgerResult.ok([]) },
) {
  const database = existing ?? createLocalLedger(":memory:");
  let shift = 0;
  if (!existing)
    database.hostOwner.claim({
      userId: ownerId,
      login: "sampleviewer",
      revision: crypto.randomUUID(),
      scopes: ["user:read:chat", "user:write:chat"],
      sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
    });
  const reader: FakeReader = { channels: [], emit: null };
  const irc: FakeReader = { channels: [], emit: null };
  const lookups: { token: string; login: string }[] = [];
  const sent: { token: string; actor: string; channel: string; message: string }[] = [];
  const badgeLoads: { token: string; channel: string | null }[] = [];
  const headerReads: { token: string; read: string; channel: string }[] = [];
  const cardReads: string[] = [];
  const emoteLoads: { provider: string; channel: string | null; token: string | null }[] = [];
  const runtime = await createOwnerTwitchRuntime({
    clientId: "public-client",
    token: {
      account: async () => LedgerResult.ok(signedIn),
      ownerId: () => LedgerResult.ok(ownerId),
    },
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
    now: () => new Date(now().getTime() + shift),
    recentMessages: {
      read: async (_, login) => {
        recent.logins.push(login);
        return recent.answer();
      },
    },
    chatSource: {
      connect(input) {
        reader.channels = input.channels;
        reader.emit = input.onEvent;
        for (const channel of input.channels) input.onState(channel, "live");
        return {
          update: (channels) => {
            reader.channels = channels;
            for (const channel of channels) input.onState(channel, "live");
          },
          close: () => undefined,
        };
      },
    },
    ircSource: {
      connect(input) {
        irc.channels = input.channels;
        irc.emit = input.onEvent;
        for (const channel of input.channels) input.onState(channel, "live");
        return {
          update: (channels) => {
            irc.channels = channels;
            for (const channel of channels) input.onState(channel, "live");
          },
          close: () => undefined,
        };
      },
    },
    channelSource: {
      resolve: async (account, query) => {
        if (query.kind !== "login")
          return LedgerResult.ok(
            [...directory.values()].filter((known) => query.values.includes(known.userId)),
          );
        lookups.push({ token: account.tokens.accessToken, login: query.value });
        const found = directory.get(query.value);
        return LedgerResult.ok(found ? [found] : []);
      },
    },
    chatSender: {
      send: async (token, actor, input) => {
        sent.push({ token, actor, channel: input.channelId, message: input.message });
        return LedgerResult.ok({ kind: "sent", messageId: "m-1" });
      },
    },
    headerSource: {
      streams: async (account, channels) => {
        headerReads.push({
          token: account.tokens.accessToken,
          read: "streams",
          channel: channels.join(","),
        });
        return LedgerResult.ok(
          new Map([
            [
              hostId,
              { viewers: 9, startedAt: "2026-11-10T11:00:00Z", title: "Hunt", category: "Slots" },
            ],
          ]),
        );
      },
      avatars: async () => LedgerResult.ok(new Map()),
      modes: async (account, channel) => {
        headerReads.push({ token: account.tokens.accessToken, read: "modes", channel });
        return LedgerResult.ok({
          channelId: channel,
          slowSeconds: null,
          followerMinutes: 10,
          subscribers: true,
          emotes: false,
          unique: false,
        });
      },
      chatters: async (account, channel, cursor) => {
        headerReads.push({
          token: account.tokens.accessToken,
          read: `chatters:${cursor ?? ""}`,
          channel,
        });
        return LedgerResult.ok({
          total: 2,
          cursor: null,
          chatters: [
            { userId: ownerId, login: "sampleviewer", name: "SampleViewer" },
            { userId: hostId, login: "membera", name: "MemberA" },
          ],
        });
      },
      roleList: async (_, list) => LedgerResult.ok(new Set(list === "vips" ? [hostId] : [])),
    },
    userCardSource: {
      profile: async (account, userId) => {
        cardReads.push(`profile:${account.tokens.accessToken}:${userId}`);
        return LedgerResult.ok({
          login: "viewer",
          displayName: "Viewer",
          profileImageUrl: null,
          createdAt: "2020-03-03T10:00:00Z",
          broadcasterType: "none",
        });
      },
      follow: async () => {
        cardReads.push("follow");
        return LedgerResult.ok({ kind: "following", since: "2024-03-03T10:00:00Z" });
      },
      subscription: async () => {
        cardReads.push("subscription");
        return LedgerResult.ok({ tier: "tier_1", gifter: null });
      },
      moderator: async () => {
        cardReads.push("moderator");
        return LedgerResult.ok(false);
      },
      vip: async () => {
        cardReads.push("vip");
        return LedgerResult.ok(true);
      },
      ban: async () => {
        cardReads.push("ban");
        return LedgerResult.ok({ kind: "none" });
      },
    },
    emoteSource: {
      thirdParty: async (provider, channel) => {
        emoteLoads.push({ provider, channel, token: null });
        if (provider === "bttv")
          return LedgerResult.error("request_failed", "BTTV did not answer. Retry later.");
        return LedgerResult.ok(
          provider === "7tv"
            ? channel
              ? [
                  emote("7tv", "channel", "catJAM"),
                  emote("7tv", "channel", "RainTime", { overlay: true }),
                ]
              : [emote("7tv", "global", "EZ")]
            : channel
              ? []
              : [emote("ffz", "global", "LilZ")],
        );
      },
      native: async (account, channel) => {
        emoteLoads.push({ provider: "twitch", channel, token: account.tokens.accessToken });
        return LedgerResult.ok([
          emote("twitch", "user", "Kappa"),
          emote("twitch", "user", "memberaHype", { ownerId: hostId }),
          emote("twitch", "user", "ghostWave", { ownerId: ownerId }),
        ]);
      },
    },
    badgeSource: {
      load: async (account, channel) => {
        badgeLoads.push({ token: account.tokens.accessToken, channel });
        return LedgerResult.ok(
          channel
            ? [
                {
                  setId: "subscriber",
                  version: "12",
                  title: "1-Year Subscriber",
                  imageUrl: "https://static-cdn.jtvnw.net/badges/v1/channel-sub/2",
                },
              ]
            : [
                {
                  setId: "subscriber",
                  version: "12",
                  title: "Subscriber",
                  imageUrl: "https://static-cdn.jtvnw.net/badges/v1/global-sub/2",
                },
                {
                  setId: "moderator",
                  version: "1",
                  title: "Moderator",
                  imageUrl: "https://static-cdn.jtvnw.net/badges/v1/moderator/2",
                },
              ],
        );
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
  return {
    database,
    runtime,
    app,
    reader,
    irc,
    sent,
    badgeLoads,
    headerReads,
    cardReads,
    emoteLoads,
    lookups,
    as: (next: LedgerActor) => {
      actor = next;
    },
    advance: (ms: number) => {
      shift += ms;
    },
  };
}

/** Reads SSE events until `count` arrived. */
async function events(response: Response, count: number) {
  const body = response.body?.getReader();
  if (!body) throw new Error("no stream");
  const found: { event: string; data: string }[] = [];
  let text = "";
  while (found.length < count) {
    const chunk = await body.read();
    if (chunk.done) break;
    text += new TextDecoder().decode(chunk.value);
    let end = text.indexOf("\n\n");
    while (end >= 0) {
      const block = text.slice(0, end);
      text = text.slice(end + 2);
      const event = /^event: (.*)$/m.exec(block)?.[1] ?? "";
      const data = /^data: (.*)$/m.exec(block)?.[1] ?? "";
      found.push({ event, data });
      end = text.indexOf("\n\n");
    }
  }
  await body.cancel();
  return found;
}

it("streams the owner's chat and joined channels, and sends with the owner's own token", async () => {
  const f = await fixture();
  try {
    f.database.hostWorkspaces.save({
      id: crypto.randomUUID(),
      origin: "https://f00dfeed12345678.abc.opentunnel.xyz",
      host: { userId: hostId, login: "membera" },
      member: { userId: ownerId, login: "sampleviewer", grants: ["calls"] },
      pairedAt: now().toISOString(),
      sealed: { nonce: "c".repeat(24), ciphertext: "d".repeat(64) },
    });
    const listed = await (await f.app.request("/api/chat/channels")).json();
    expect(listed).toEqual([
      { userId: ownerId, login: "sampleviewer", kind: "own", reader: "eventsub" },
      { userId: hostId, login: "membera", kind: "joined", reader: "eventsub" },
    ]);

    const first = await events(await f.app.request(`/api/chat/events?channelId=${ownerId}`), 2);
    expect(first[0]?.event).toBe("channels");
    expect(twitchChatFrameSchema.parse(JSON.parse(first[1]?.data ?? "")).kind).toBe("full");
    f.reader.emit?.({
      kind: "message",
      message: {
        id: "msg-1",
        channelId: ownerId,
        userId: hostId,
        name: "MemberA",
        login: "membera",
        text: "hello",
        color: null,
        badges: [],
        parts: [{ kind: "text", text: "hello" }],
        reply: null,
        source: null,
      },
    });
    const second = await events(await f.app.request(`/api/chat/events?channelId=${ownerId}`), 2);
    const frame = twitchChatFrameSchema.parse(JSON.parse(second[1]?.data ?? ""));
    expect(frame.kind === "full" && frame.snapshot.messages.map((message) => message.text)).toEqual(
      ["hello"],
    );

    const response = await f.app.request("/api/chat/messages", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ channelId: hostId, message: "gl!" }),
    });
    expect(await response.json()).toEqual({ kind: "sent", messageId: "m-1" });
    expect(f.sent).toEqual([
      { token: "owner-token", actor: ownerId, channel: hostId, message: "gl!" },
    ]);
    // Channels outside the owner's own and joined ones are refused.
    const elsewhere = await f.app.request("/api/chat/messages", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ channelId: "9999", message: "hi" }),
    });
    expect(elsewhere.status).toBe(403);

    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request("/api/chat/channels")).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("resolves badge art for the owner's channels with the owner's token, channel versions first, cached", async () => {
  const f = await fixture();
  try {
    const response = await f.app.request(`/api/chat/badges/${ownerId}`);
    expect(response.status).toBe(200);
    const catalogue = twitchBadgeCatalogueSchema.parse(await response.json());
    expect(catalogue).toEqual({
      badges: [
        {
          setId: "subscriber",
          version: "12",
          title: "1-Year Subscriber",
          imageUrl: "https://static-cdn.jtvnw.net/badges/v1/channel-sub/2",
        },
        {
          setId: "moderator",
          version: "1",
          title: "Moderator",
          imageUrl: "https://static-cdn.jtvnw.net/badges/v1/moderator/2",
        },
      ],
      unavailable: [],
    });
    // A second read within the hour is served from the cache.
    expect((await f.app.request(`/api/chat/badges/${ownerId}`)).status).toBe(200);
    expect(
      f.badgeLoads.toSorted((a, b) => String(a.channel).localeCompare(String(b.channel))),
    ).toEqual([
      { token: "owner-token", channel: ownerId },
      { token: "owner-token", channel: null },
    ]);

    // Channels this device does not read, malformed IDs and selectors are refused without reading Twitch.
    expect((await f.app.request("/api/chat/badges/9999")).status).toBe(403);
    expect((await f.app.request("/api/chat/badges/not-an-id")).status).toBe(400);
    expect((await f.app.request(`/api/chat/badges/${ownerId}?actor=4004`)).status).toBe(400);
    expect(f.badgeLoads).toHaveLength(2);

    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request(`/api/chat/badges/${ownerId}`)).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("serves a channel's emotes, naming a provider that failed, with owned Twitch emotes labelled by channel", async () => {
  const f = await fixture();
  try {
    const response = await f.app.request(`/api/chat/emotes/${ownerId}`);
    expect(response.status).toBe(200);
    const set = ownerChatEmoteSetSchema.parse(await response.json());
    expect(set.channelId).toBe(ownerId);
    expect(
      set.emotes.map((entry) => [
        entry.provider,
        entry.scope,
        entry.name,
        entry.group,
        entry.zeroWidth,
      ]),
    ).toEqual([
      ["twitch", "user", "Kappa", "Twitch", false],
      ["twitch", "user", "memberaHype", "MemberA", false],
      ["twitch", "user", "ghostWave", "SampleViewer", false],
      ["7tv", "global", "EZ", "Global", false],
      ["7tv", "channel", "catJAM", "Channel", false],
      ["7tv", "channel", "RainTime", "Channel", true],
      ["ffz", "global", "LilZ", "Global", false],
    ]);
    expect(set.emotes[4]?.images).toEqual({
      small: "https://cdn.7tv.app/emote/catJAM/1x.webp",
      large: "https://cdn.7tv.app/emote/catJAM/2x.webp",
      still: "https://cdn.7tv.app/emote/catJAM/1x_static.webp",
      largeStill: "https://cdn.7tv.app/emote/catJAM/2x_static.webp",
    });
    // BTTV failing leaves the other providers served, and says which sets are missing and why.
    expect(set.providers.filter((provider) => provider.state.kind === "unavailable")).toEqual([
      {
        provider: "bttv",
        scope: "global",
        state: { kind: "unavailable", message: "BTTV did not answer. Retry later." },
      },
      {
        provider: "bttv",
        scope: "channel",
        state: { kind: "unavailable", message: "BTTV did not answer. Retry later." },
      },
    ]);
    // Only the owner's own emotes use their token; public sets are read without one, and everything is cached.
    expect((await f.app.request(`/api/chat/emotes/${ownerId}`)).status).toBe(200);
    expect(f.emoteLoads.filter((load) => load.token !== null)).toEqual([
      { provider: "twitch", channel: ownerId, token: "owner-token" },
    ]);
    expect(f.emoteLoads).toHaveLength(7);

    expect((await f.app.request("/api/chat/emotes/9999")).status).toBe(403);
    expect((await f.app.request("/api/chat/emotes/not-an-id")).status).toBe(400);
    expect((await f.app.request(`/api/chat/emotes/${ownerId}?refresh=1`)).status).toBe(400);
    expect(f.emoteLoads).toHaveLength(7);
    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request(`/api/chat/emotes/${ownerId}`)).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

/** A JSON request; `body` is already serialized. */
const json = (method: string, body: string) => ({
  method,
  headers: { "Content-Type": "application/json" },
  body,
});

function chatMessage(id: string, channelId: string, login: string, text: string) {
  return {
    kind: "message" as const,
    message: {
      id,
      channelId: twitchUserIdSchema.parse(channelId),
      userId: twitchUserIdSchema.parse(login === "viewer" ? "3003" : "3004"),
      name: login,
      login,
      text,
      color: null,
      badges: [],
      parts: [{ kind: "text" as const, text }],
      reply: null,
      source: null,
    },
  };
}

it("adds channels by login with the owner's token, follows them in the reader, and keeps them for the owner", async () => {
  const f = await fixture();
  try {
    // The reader starts with the owner's channel.
    expect(f.runtime.chat.snapshot(ownerId).ok).toBe(true);
    expect(f.reader.channels).toEqual([ownerId]);
    const empty = ownerChatMonitoredSchema.parse(
      await (await f.app.request("/api/chat/monitored")).json(),
    );
    expect(empty).toEqual({ channels: [], limit: chatWorkspaceLimits.channels });

    const added = await f.app.request(
      "/api/chat/monitored",
      json("POST", JSON.stringify({ login: " Extra0 " })),
    );
    expect(added.status).toBe(200);
    expect(ownerChatMonitoredSchema.parse(await added.json()).channels).toEqual(
      [...directory.values()].filter((channel) => channel.login === "extra0"),
    );
    expect(f.lookups).toEqual([{ token: "owner-token", login: "extra0" }]);
    expect(f.reader.channels).toEqual([ownerId, "7000"]);
    const listed = ownerChatChannelSchema
      .array()
      .parse(await (await f.app.request("/api/chat/channels")).json());
    expect(listed.map((channel) => [channel.login, channel.kind])).toEqual([
      ["sampleviewer", "own"],
      ["extra0", "monitored"],
    ]);
    // Monitored channels are readable and sendable like the others; moderation still asks Twitch for the role.
    expect(f.runtime.chat.snapshot(twitchUserIdSchema.parse("7000")).ok).toBe(true);

    // The owner's channel, unknown logins and malformed input add nothing.
    const own = await f.app.request(
      "/api/chat/monitored",
      json("POST", JSON.stringify({ login: "sampleviewer" })),
    );
    expect(own.status).toBe(400);
    expect(
      (
        await f.app.request(
          "/api/chat/monitored",
          json("POST", JSON.stringify({ login: "nobody" })),
        )
      ).status,
    ).toBe(404);
    expect(
      (
        await f.app.request(
          "/api/chat/monitored",
          json("POST", JSON.stringify({ login: "bad login" })),
        )
      ).status,
    ).toBe(400);
    expect(
      (
        await f.app.request(
          "/api/chat/monitored",
          json("POST", JSON.stringify({ login: "extra1", extra: 1 })),
        )
      ).status,
    ).toBe(400);

    // Far more than the chat socket's EventSub budget: the earliest-added fill it, the rest are read over IRC.
    for (let index = 1; index < 60; index++)
      expect(
        (
          await f.app.request(
            "/api/chat/monitored",
            json("POST", JSON.stringify({ login: `extra${index}` })),
          )
        ).status,
      ).toBe(200);
    expect(f.reader.channels).toHaveLength(chatEventSubBudget.channels);
    const overflow = Array.from({ length: 5 }, (_, index) => String(7055 + index));
    expect(f.irc.channels).toEqual(overflow);
    const routes = ownerChatChannelSchema
      .array()
      .parse(await (await f.app.request("/api/chat/channels")).json());
    expect(routes.find((channel) => channel.login === "extra0")?.reader).toBe("eventsub");
    expect(routes.find((channel) => channel.login === "extra59")?.reader).toBe("irc");
    // Reordering the tabs moves no channel between readers.
    const order = routes
      .filter((channel) => channel.kind === "monitored")
      .map((channel) => channel.userId)
      .toReversed();
    expect(
      (
        await f.app.request(
          "/api/chat/monitored/order",
          json("PUT", JSON.stringify({ channelIds: order })),
        )
      ).status,
    ).toBe(200);
    expect(f.irc.channels).toEqual(overflow);

    // Removing an EventSub channel moves the earliest-added IRC channel onto EventSub.
    const removed = await f.app.request("/api/chat/monitored/7000", { method: "DELETE" });
    expect(ownerChatMonitoredSchema.parse(await removed.json()).channels).toHaveLength(59);
    expect(f.reader.channels).not.toContain("7000");
    expect(f.reader.channels).toContain("7055");
    expect(f.irc.channels).toEqual(overflow.slice(1));
    expect(
      (await f.app.request("/api/chat/monitored/not-an-id", { method: "DELETE" })).status,
    ).toBe(400);

    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request("/api/chat/monitored")).status).toBe(403);
    expect(
      (
        await f.app.request(
          "/api/chat/monitored",
          json("POST", JSON.stringify({ login: "extra0" })),
        )
      ).status,
    ).toBe(403);
  } finally {
    await f.runtime.close();
  }
  // A restarted service keeps the owner's added channels.
  const again = await fixture(f.database);
  try {
    const kept = ownerChatMonitoredSchema.parse(
      await (await again.app.request("/api/chat/monitored")).json(),
    );
    expect(kept.channels).toHaveLength(59);
  } finally {
    await again.runtime.close();
    f.database.close();
  }
});

it("keeps opt-in saved logs of every channel the owner reads, searchable, paged and deletable", async () => {
  const f = await fixture();
  try {
    // Other saved chat preferences survive changing the logging policy.
    expect(
      f.database.chatWorkspace.ensure(ownerId, []).ok &&
        f.database.chatWorkspace.preferences(ownerId, 0, {
          ...ChatPreferences.defaults(),
          favorites: ["kept"],
        }).ok,
    ).toBe(true);
    const off = chatLogStatusSchema.parse(
      await (await f.app.request("/api/chat/logs/status")).json(),
    );
    expect(off.policy).toEqual({
      kind: "off",
      retentionDays: 7,
      limit: "1gb",
      channels: { kind: "all", except: [] },
    });
    expect(off.messages).toBe(0);
    expect(f.reader.emit).toBeNull();

    expect(
      (
        await f.app.request(
          "/api/chat/monitored",
          json("POST", JSON.stringify({ login: "extra0" })),
        )
      ).status,
    ).toBe(200);
    expect(
      (
        await f.app.request(
          "/api/chat/logs/policy",
          json("PUT", JSON.stringify({ kind: "on", retentionDays: 5 })),
        )
      ).status,
    ).toBe(400);
    const on = await f.app.request(
      "/api/chat/logs/policy",
      json("PUT", JSON.stringify({ kind: "on", retentionDays: 30 })),
    );
    expect(chatLogStatusSchema.parse(await on.json()).policy).toEqual({
      kind: "on",
      retentionDays: 30,
      limit: "1gb",
      channels: { kind: "all", except: [] },
    });
    expect(f.database.chatWorkspace.read(ownerId)).toMatchObject({
      ok: true,
      value: { settings: { preferences: { favorites: ["kept"] } } },
    });
    // Capture starts without an open chat view.
    expect(f.reader.channels).toEqual([ownerId, "7000"]);
    for (let index = 0; index < 52; index++)
      f.reader.emit?.(chatMessage(`own-${index}`, ownerId, "viewer", `hello ${index}`));
    f.reader.emit?.(chatMessage("extra-1", "7000", "other", "gl on the hunt"));
    f.reader.emit?.(chatMessage("extra-2", "7000", "viewer", "deleted soon"));
    f.reader.emit?.({
      kind: "delete",
      channelId: twitchUserIdSchema.parse("7000"),
      messageId: "extra-2",
    });
    await Bun.sleep(300);

    const status = chatLogStatusSchema.parse(
      await (await f.app.request("/api/chat/logs/status")).json(),
    );
    expect(status.messages).toBe(53);
    const page = chatLogPageSchema.parse(await (await f.app.request("/api/chat/logs")).json());
    expect(page.entries).toHaveLength(50);
    expect(page.entries[0]?.message.id).toBe("extra-1");
    const older = chatLogPageSchema.parse(
      await (await f.app.request(`/api/chat/logs?before=${page.next}`)).json(),
    );
    expect(older.entries.map((entry) => entry.message.id)).toEqual(["own-2", "own-1", "own-0"]);
    expect(older.next).toBeNull();
    const search = async (query: string) =>
      chatLogPageSchema
        .parse(await (await f.app.request(`/api/chat/logs?${query}`)).json())
        .entries.map((entry) => entry.message.id);
    expect(await search("channelId=7000")).toEqual(["extra-1"]);
    expect(await search("user=Other")).toEqual(["extra-1"]);
    expect(await search("query=hello%2051")).toEqual(["own-51"]);
    expect((await f.app.request("/api/chat/logs?before=0")).status).toBe(400);
    expect((await f.app.request("/api/chat/logs?channel=7000")).status).toBe(400);

    // One channel, then everything.
    const cleared = await f.app.request("/api/chat/logs/7000", { method: "DELETE" });
    expect(chatLogStatusSchema.parse(await cleared.json()).messages).toBe(52);
    expect(await search("channelId=7000")).toEqual([]);
    const all = await f.app.request("/api/chat/logs", { method: "DELETE" });
    expect(chatLogStatusSchema.parse(await all.json())).toMatchObject({ messages: 0, bytes: 0 });

    // Turning logging off stops capture.
    await f.app.request(
      "/api/chat/logs/policy",
      json("PUT", JSON.stringify({ kind: "off", retentionDays: 30 })),
    );
    f.reader.emit?.(chatMessage("after-off", ownerId, "viewer", "not kept"));
    await Bun.sleep(300);
    expect(await search("")).toEqual([]);

    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request("/api/chat/logs")).status).toBe(403);
    expect((await f.app.request("/api/chat/logs", { method: "DELETE" })).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("resumes capture after a restart when logging is on, recording the gap, and drains queued messages on close", async () => {
  const f = await fixture();
  await f.app.request(
    "/api/chat/logs/policy",
    json("PUT", JSON.stringify({ kind: "on", retentionDays: 1 })),
  );
  await f.runtime.close();
  const before = f.database.chatLogs.status(ownerId);
  const again = await fixture(f.database);
  try {
    expect(again.reader.channels).toEqual([ownerId]);
    const status = chatLogStatusSchema.parse(
      await (await again.app.request("/api/chat/logs/status")).json(),
    );
    expect(before.ok && status.gaps).toBe(before.ok ? before.value.gaps + 1 : -1);
    again.reader.emit?.(chatMessage("queued", ownerId, "viewer", "drained on close"));
  } finally {
    await again.runtime.close();
  }
  const saved = f.database.chatLogs.search(ownerId, { user: "", query: "" }, now().toISOString());
  expect(saved.ok && saved.value.entries.map((entry) => entry.message.id)).toEqual(["queued"]);
  f.database.close();
});

it("looks up a Twitch user by login with the owner's token for chat commands", async () => {
  const f = await fixture();
  try {
    const found = await f.app.request("/api/chat/users/MemberA");
    expect(chatChannelSchema.parse(await found.json())).toEqual({
      userId: hostId,
      login: "membera",
      name: "MemberA",
    });
    expect(f.lookups).toEqual([{ token: "owner-token", login: "membera" }]);
    expect((await f.app.request("/api/chat/users/nobody")).status).toBe(404);
    expect((await f.app.request("/api/chat/users/not%20a%20login")).status).toBe(400);
    expect(f.lookups).toHaveLength(2);
    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request("/api/chat/users/membera")).status).toBe(403);
    expect(f.lookups).toHaveLength(2);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("serves the chat header's status, modes, chatters and tab order to the owner only", async () => {
  const f = await fixture();
  try {
    f.database.hostWorkspaces.save({
      id: crypto.randomUUID(),
      origin: "https://f00dfeed12345678.abc.opentunnel.xyz",
      host: { userId: hostId, login: "membera" },
      member: { userId: ownerId, login: "sampleviewer", grants: ["calls"] },
      pairedAt: now().toISOString(),
      sealed: { nonce: "c".repeat(24), ciphertext: "d".repeat(64) },
    });
    const status = ownerChatStatusSchema.parse(
      await (await f.app.request("/api/chat/status")).json(),
    );
    expect(
      status.channels.map((channel) => [channel.userId, channel.live?.viewers ?? null]),
    ).toEqual([
      [ownerId, null],
      [hostId, 9],
    ]);
    expect((await f.app.request("/api/chat/status?x=1")).status).toBe(400);

    const modes = ownerChatModesSchema.parse(
      await (await f.app.request(`/api/chat/modes/${hostId}`)).json(),
    );
    expect(modes).toMatchObject({ channelId: hostId, followerMinutes: 10, subscribers: true });
    // Only channels this device reads chat in.
    expect((await f.app.request("/api/chat/modes/9999")).status).toBe(403);

    const own = ownerChattersPageSchema.parse(
      await (await f.app.request(`/api/chat/chatters/${ownerId}`)).json(),
    );
    expect(own.roles === "listed" && own.chatters.map((chatter) => chatter.role)).toEqual([
      "broadcaster",
      "vip",
    ]);
    const joined = ownerChattersPageSchema.parse(
      await (await f.app.request(`/api/chat/chatters/${hostId}?after=c2`)).json(),
    );
    expect(joined.roles).toBe("unlisted");
    expect((await f.app.request(`/api/chat/chatters/${hostId}?first=5`)).status).toBe(400);
    expect(f.headerReads.every((read) => read.token === "owner-token")).toBe(true);
    expect(f.headerReads.map((read) => read.read)).toEqual([
      "streams",
      "modes",
      "chatters:",
      "chatters:c2",
    ]);

    for (const login of ["extra0", "extra1", "extra2"])
      await f.app.request("/api/chat/monitored", json("POST", JSON.stringify({ login })));
    const order = ["7002", "7000", "7001"];
    const moved = await f.app.request(
      "/api/chat/monitored/order",
      json("PUT", JSON.stringify({ channelIds: order })),
    );
    expect(
      ownerChatMonitoredSchema
        .parse(await moved.json())
        .channels.map((channel): string => channel.userId),
    ).toEqual(order);
    const listed = ownerChatChannelSchema
      .array()
      .parse(await (await f.app.request("/api/chat/channels")).json());
    expect(listed.map((channel): string => channel.userId)).toEqual([ownerId, hostId, ...order]);
    const stale = await f.app.request(
      "/api/chat/monitored/order",
      json("PUT", JSON.stringify({ channelIds: ["7002", "7000"] })),
    );
    expect(stale.status).toBe(409);
    expect(
      (
        await f.app.request(
          "/api/chat/monitored/order",
          json("PUT", JSON.stringify({ channelIds: "7002" })),
        )
      ).status,
    ).toBe(400);

    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request("/api/chat/status")).status).toBe(403);
    expect((await f.app.request(`/api/chat/chatters/${ownerId}`)).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("reads a user's card in the owner's channel with the owner's own token, cached until fresh", async () => {
  const scopes = [...owner.identity.scopes, ...TwitchUserCard.requestedScopes];
  const f = await fixture(undefined, {
    ...owner,
    identity: { ...owner.identity, scopes },
  });
  try {
    expect(f.runtime.chat.snapshot(ownerId).ok).toBe(true);
    const sent = chatMessage("sub-1", ownerId, "viewer", "hi");
    f.reader.emit?.({
      ...sent,
      message: { ...sent.message, badges: [{ setId: "subscriber", version: "12", months: 14 }] },
    });
    const response = await f.app.request(`/api/chat/users/${ownerId}/3003/card`);
    expect(response.status).toBe(200);
    const card = twitchUserCardSchema.parse(await response.json());
    expect(card.subscription).toEqual({
      kind: "ready",
      value: { kind: "subscribed", tier: "tier_1", gifter: null, months: 14 },
    });
    expect(card.vip).toEqual({ kind: "ready", value: { value: true, source: "twitch" } });
    expect(f.cardReads).toContain("profile:owner-token:3003");
    const count = f.cardReads.length;
    expect((await f.app.request(`/api/chat/users/${ownerId}/3003/card`)).status).toBe(200);
    expect(f.cardReads).toHaveLength(count);
    expect((await f.app.request(`/api/chat/users/${ownerId}/3003/card?fresh=1`)).status).toBe(200);
    expect(f.cardReads).toHaveLength(count * 2);

    // Channels this device does not read, malformed IDs and other query fields read nothing.
    expect((await f.app.request("/api/chat/users/9999/3003/card")).status).toBe(403);
    expect((await f.app.request(`/api/chat/users/${ownerId}/viewer/card`)).status).toBe(400);
    expect((await f.app.request(`/api/chat/users/${ownerId}/3003/card?fresh=yes`)).status).toBe(
      400,
    );
    expect((await f.app.request(`/api/chat/users/${ownerId}/3003/card?actor=1`)).status).toBe(400);
    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request(`/api/chat/users/${ownerId}/3003/card`)).status).toBe(403);
    expect(f.cardReads).toHaveLength(count * 2);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

/** A `PUT /api/chat/preferences` body as the client writes it. */
type ChatPreferencesPut = z.input<typeof chatPreferencesInputSchema>;

it("saves the owner's chat customization revision-checked, keeping the logging policy on its own route", async () => {
  const f = await fixture();
  try {
    const read = chatPreferencesRecordSchema.parse(
      await (await f.app.request("/api/chat/preferences")).json(),
    );
    expect(read.preferences.appearance.clock).toBe("24h");
    const put = (body: ChatPreferencesPut) =>
      f.app.request("/api/chat/preferences", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
    const preferences: ChatPreferencesPut["preferences"] = {
      ...read.preferences,
      appearance: { ...read.preferences.appearance, clock: "12h", compact: false },
      highlights: [
        {
          id: "gg",
          matcher: { kind: "word", value: "gg", caseSensitive: false },
          color: "#f6c177",
        },
      ],
      ignores: [{ id: "bot", matcher: { kind: "user", value: "Nightbot" }, action: "hide" }],
      // Ignored here: logging changes only through /logs/policy.
      logging: chatLoggingSchema.parse({ kind: "on", retentionDays: 30 }),
    };
    const saved = await put({ expectedRevision: read.revision, preferences });
    expect(saved.status).toBe(200);
    const record = chatPreferencesRecordSchema.parse(await saved.json());
    expect(record.revision).toBe(read.revision + 1);
    expect(record.preferences.appearance).toMatchObject({ clock: "12h", compact: false });
    expect(record.preferences.ignores[0]?.matcher).toEqual({ kind: "user", value: "nightbot" });
    expect(record.preferences.logging).toEqual({
      kind: "off",
      retentionDays: 7,
      limit: "1gb",
      channels: { kind: "all", except: [] },
    });
    // A stale revision is refused and nothing changes.
    expect((await put({ expectedRevision: read.revision, preferences })).status).toBe(409);
    const tooMany: ChatPreferencesPut["preferences"] = {
      ...preferences,
      highlights: Array.from({ length: 41 }, (_, index) => ({
        id: `rule-${index}`,
        matcher: { kind: "contains", value: "x" },
        color: "#f6c177",
      })),
    };
    expect((await put({ expectedRevision: record.revision, preferences: tooMany })).status).toBe(
      400,
    );
    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request("/api/chat/preferences")).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("keeps deleted messages with their moderation entries in the owner's chat stream", async () => {
  const f = await fixture();
  try {
    await events(await f.app.request(`/api/chat/events?channelId=${ownerId}`), 2);
    f.reader.emit?.({
      kind: "message",
      message: {
        id: "msg-1",
        channelId: ownerId,
        userId: hostId,
        name: "MemberA",
        login: "membera",
        text: "spam",
        color: null,
        badges: [],
        parts: [{ kind: "text", text: "spam" }],
        reply: null,
        source: null,
        style: "intro",
      },
    });
    f.reader.emit?.({ kind: "delete", channelId: ownerId, messageId: "msg-1" });
    f.reader.emit?.({
      kind: "clear_user",
      channelId: ownerId,
      userId: hostId,
      login: "membera",
      name: "MemberA",
    });
    const shown = await events(await f.app.request(`/api/chat/events?channelId=${ownerId}`), 2);
    const frame = twitchChatFrameSchema.parse(JSON.parse(shown[1]?.data ?? ""));
    if (frame.kind !== "full") throw new Error("expected a full frame");
    expect(frame.snapshot.messages.map((message) => [message.id, message.style])).toEqual([
      ["msg-1", "intro"],
    ]);
    expect(frame.snapshot.moderation?.map((line) => line.kind)).toEqual(["delete", "clear_user"]);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("reads a channel's earlier messages from saved logs, then recent chat once, never with a token", async () => {
  const recent: RecentFake = { logins: [], answer: () => LedgerResult.ok([]) };
  const first = await fixture(undefined, owner, recent);
  await first.app.request(
    "/api/chat/logs/policy",
    json("PUT", JSON.stringify({ kind: "on", retentionDays: 30 })),
  );
  for (let index = 0; index < 30; index++) {
    first.advance(1000);
    first.reader.emit?.(chatMessage(`saved-${index}`, ownerId, "viewer", `line ${index}`));
  }
  await Bun.sleep(300);
  await first.runtime.close();
  // After a restart the live view starts empty; the logs remember.
  const f = await fixture(first.database, owner, recent);
  try {
    f.advance(60_000);
    f.reader.emit?.(chatMessage("live-0", ownerId, "viewer", "back again"));
    f.advance(1000);
    f.reader.emit?.(chatMessage("live-1", ownerId, "viewer", "still here"));
    await Bun.sleep(300);
    const live = f.runtime.chat.snapshot(ownerId);
    if (!live.ok) throw new Error(live.error.message);
    const oldest = live.value.messages[0];
    expect(oldest?.id).toBe("live-0");
    const read = async (query: string) => {
      const response = await f.app.request(`/api/chat/history/${ownerId}?${query}`);
      expect(response.status).toBe(200);
      return chatHistoryPageSchema.parse(await response.json());
    };
    const page = await read(
      `beforeId=live-0&beforeAt=${encodeURIComponent(oldest?.receivedAt ?? "")}&limit=10`,
    );
    expect(page.messages.map((message) => message.id)).toEqual(
      Array.from({ length: 10 }, (_, index) => `saved-${20 + index}`),
    );
    expect([page.more, page.recent]).toEqual([true, "not_needed"]);
    expect(recent.logins).toEqual([]);

    // The logs run out: recent chat fills in what is older, without repeats or anything newer.
    const firstSaved = page.messages[0]?.receivedAt ?? "";
    const before = new Date(Date.parse(firstSaved) - 30_000).toISOString();
    recent.answer = () =>
      LedgerResult.ok([
        twitchChatMessageSchema.parse({
          ...chatMessage("robotty-old", ownerId, "viewer", "from before").message,
          receivedAt: before,
        }),
        twitchChatMessageSchema.parse({
          ...chatMessage("saved-3", ownerId, "viewer", "line 3").message,
          receivedAt: before,
        }),
        twitchChatMessageSchema.parse({
          ...chatMessage("robotty-new", ownerId, "viewer", "newer than asked").message,
          receivedAt: "2030-01-01T00:00:00.000Z",
        }),
      ]);
    const rest = await read(
      `beforeId=saved-20&beforeAt=${encodeURIComponent(firstSaved)}&limit=500`,
    );
    expect(rest.messages.map((message) => message.id)).toEqual([
      "robotty-old",
      ...Array.from({ length: 20 }, (_, index) => `saved-${index}`),
    ]);
    expect([rest.more, rest.recent]).toEqual([false, "loaded"]);
    expect(recent.logins).toEqual(["sampleviewer"]);
    // Read once: asking again within ten minutes does not contact it.
    expect((await read(`beforeId=saved-0&beforeAt=${encodeURIComponent(firstSaved)}`)).recent).toBe(
      "not_needed",
    );
    expect(recent.logins).toHaveLength(1);

    // Turned off in the chat settings, it is never asked.
    const settings = chatPreferencesRecordSchema.parse(
      await (await f.app.request("/api/chat/preferences")).json(),
    );
    const put = (recentMessages: boolean, expectedRevision: number) =>
      f.app.request(
        "/api/chat/preferences",
        json(
          "PUT",
          JSON.stringify({
            expectedRevision,
            preferences: { ...settings.preferences, recentMessages },
          }),
        ),
      );
    const off = chatPreferencesRecordSchema.parse(
      await (await put(false, settings.revision)).json(),
    );
    f.advance(11 * 60_000);
    expect((await read("beforeId=saved-0")).recent).toBe("off");
    expect(recent.logins).toHaveLength(1);
    await put(true, off.revision);

    // A failure is tried once more a minute later, then not again.
    recent.answer = () => LedgerResult.error("request_failed", "Fixture outage");
    expect((await read("beforeId=saved-0")).recent).toBe("unavailable");
    expect((await read("beforeId=saved-0")).recent).toBe("unavailable");
    expect(recent.logins).toHaveLength(2);
    f.advance(61_000);
    expect((await read("beforeId=saved-0")).recent).toBe("unavailable");
    f.advance(60 * 60_000);
    expect((await read("beforeId=saved-0")).recent).toBe("unavailable");
    expect(recent.logins).toHaveLength(3);

    expect((await f.app.request(`/api/chat/history/${ownerId}?limit=900`)).status).toBe(400);
    expect((await f.app.request(`/api/chat/history/${ownerId}?token=x`)).status).toBe(400);
    expect((await f.app.request("/api/chat/history/7777")).status).toBe(403);
    f.as(LedgerActor.member(hostId, ["calls"]));
    expect((await f.app.request(`/api/chat/history/${ownerId}`)).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

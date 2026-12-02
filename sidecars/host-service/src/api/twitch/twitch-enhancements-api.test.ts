import { expect, it } from "bun:test";
import { Hono } from "hono";
import { z } from "zod";
import { createLocalLedger } from "../../storage/local-ledger";
import { createTwitchTokenVault } from "../../adapters/twitch/auth/twitch-token-vault";
import { createTwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import { createTwitchChatAccess } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { createTwitchChatService } from "@ghost-stream/domain/twitch/chat/twitch-chat-service.ts";
import { createTwitchModerationService } from "@ghost-stream/domain/twitch/moderation/twitch-moderation-service.ts";
import { createChatEmoteService } from "@ghost-stream/domain/twitch/chat/chat-emote-service.ts";
import {
  createTwitchBadgeService,
  twitchBadgeCatalogueSchema,
} from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import { chatEmoteCatalogueSchema } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import {
  TwitchModeration,
  twitchModerationSnapshotSchema,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type {
  TwitchModerationEventSource,
  TwitchModerationCommand,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor as Actor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createTwitchAuthApi } from "./twitch-auth-api";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";

const origin = "https://chat.example.test";
const ids = {
  ghost: twitchUserIdSchema.parse("101"),
  membera: twitchUserIdSchema.parse("202"),
  memberb: twitchUserIdSchema.parse("303"),
};
const jsonSchema = z.record(z.string(), z.json());
const authorizationSchema = z.object({ authorizationUrl: z.url() });

async function fixture() {
  const db = createLocalLedger(":memory:");
  const vault = await createTwitchTokenVault("ab".repeat(32), "app");
  if (!vault.ok) throw new Error(vault.error.message);
  const users = new Map([
    ["ghost", { userId: ids.ghost, login: "ghost" }],
    ["membera", { userId: ids.membera, login: "membera" }],
    ["memberb", { userId: ids.memberb, login: "memberb" }],
  ]);
  const roster = HostRoster.fixed({ userId: ids.membera, login: "membera" }, [
    { userId: ids.ghost, grants: ["calls", "giveaways"] },
    { userId: ids.memberb, grants: ["calls"] },
  ]);
  const chatAccess = createTwitchChatAccess(db.chatWorkspace, roster);
  const auth = createTwitchAuthService({
    chatAccess,
    store: db.twitch,
    vault: vault.value,
    roster,
    connectionOrigin: origin,
    now: () => 1_790_000_000_000,
    source: {
      authorizeUrl: (state) => `https://id.twitch.tv/oauth2/authorize?state=${state}`,
      exchange: async (code) => LedgerResult.ok({ accessToken: code, refreshToken: code }),
      refresh: async (token) => LedgerResult.ok({ accessToken: token, refreshToken: token }),
      validate: async (token) => {
        const user = users.get(token);
        return user
          ? LedgerResult.ok({
              ...user,
              scopes: TwitchModeration.requestedScopes,
              expiresInSeconds: 3600,
            })
          : LedgerResult.error("access_denied", "Unknown fixture user");
      },
      revoke: async () => LedgerResult.ok(undefined),
      send: async () => LedgerResult.ok({ kind: "sent", messageId: "fixture" }),
    },
  });
  const roles = new Set([`${ids.ghost}:${ids.membera}`]);
  const privateReaders: Parameters<TwitchModerationEventSource["connect"]>[0][] = [];
  const actions: {
    actor: string;
    channel: string;
    token: string;
    command: TwitchModerationCommand;
  }[] = [];
  let privateReads = 0;
  const moderation = createTwitchModerationService({
    auth,
    access: chatAccess,
    now: () => 1000,
    source: {
      moderatorOf: async () => LedgerResult.ok(false),
      role: async (account, channel) =>
        LedgerResult.ok(
          account.identity.userId === channel
            ? "broadcaster"
            : roles.has(`${account.identity.userId}:${channel}`)
              ? "moderator"
              : "viewer",
        ),
      settings: async () => {
        privateReads++;
        return LedgerResult.ok({
          slow_mode: false,
          slow_mode_wait_time: null,
          follower_mode: false,
          follower_mode_duration: null,
          subscriber_mode: false,
          emote_mode: false,
          unique_chat_mode: false,
        });
      },
      pinned: async () => LedgerResult.ok(null),
      shield: async () => LedgerResult.ok(false),
      unbanRequests: async () => LedgerResult.ok({ requests: [], cursor: null }),
      act: async (account, channel, command) => {
        actions.push({
          actor: account.identity.userId,
          channel,
          token: account.tokens.accessToken,
          command,
        });
        return LedgerResult.ok(undefined);
      },
    },
    events: {
      connect(input) {
        privateReaders.push(input);
        for (const channel of input.channels)
          for (const feature of channel.features) input.onState(channel.channelId, feature, "live");
        return { close: () => undefined };
      },
    },
  });
  const emotes = createChatEmoteService(
    {
      thirdParty: async () => LedgerResult.ok([]),
      native: async (account) =>
        LedgerResult.ok([
          {
            provider: "twitch",
            scope: "user",
            id: "25",
            code: `Own_${account.identity.login}`,
            hidden: false,
            animated: false,
            ownerId: null,
            render: {
              kind: "image",
              overlay: false,
              image: {
                url: "https://static-cdn.jtvnw.net/emoticons/v2/25/static/dark/1.0",
                staticUrl: "https://static-cdn.jtvnw.net/emoticons/v2/25/static/dark/1.0",
                largeUrl: "https://static-cdn.jtvnw.net/emoticons/v2/25/static/dark/2.0",
                largeStaticUrl: "https://static-cdn.jtvnw.net/emoticons/v2/25/static/dark/2.0",
                width: 28,
                height: 28,
              },
            },
          },
        ]),
    },
    chatAccess,
    () => 1000,
  );
  const chat = createTwitchChatService(
    auth,
    {
      connect(input) {
        for (const channel of input.channels) input.onState(channel, "live");
        return {
          update(channels) {
            for (const channel of channels) input.onState(channel, "live");
          },
          close: () => undefined,
        };
      },
    },
    chatAccess,
    { now: () => new Date().toISOString(), id: () => crypto.randomUUID() },
  );
  const app = new Hono<{ Variables: { actor: Actor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route(
    "/api/twitch",
    createTwitchAuthApi({
      auth,
      chat,
      emotes,
      moderation,
      badges: createTwitchBadgeService(
        {
          load: async () =>
            LedgerResult.ok([
              {
                setId: "moderator",
                version: "1",
                title: "Moderator",
                imageUrl: "https://static-cdn.jtvnw.net/badges/v1/fixture/2",
              },
            ]),
        },
        chatAccess,
        () => 1000,
      ),
    }),
  );
  const get = (path: string, cookie = "") =>
    app.request(new Request(`${origin}/api/twitch${path}`, { headers: { Cookie: cookie } }));
  const post = (
    path: string,
    cookie: string,
    body?: z.infer<typeof jsonSchema>,
    requestOrigin = origin,
  ) =>
    app.request(
      new Request(`${origin}/api/twitch${path}`, {
        method: "POST",
        headers: { Cookie: cookie, Origin: requestOrigin, "Content-Type": "application/json" },
        body: body ? JSON.stringify(body) : null,
      }),
    );
  const login = async (name: string) => {
    const begin = await post("/connect", "");
    const url = new URL(authorizationSchema.parse(await begin.json()).authorizationUrl);
    const cookie = begin.headers.getSetCookie()[0]?.split(";")[0] ?? "";
    const response = await get(
      `/callback?state=${url.searchParams.get("state")}&code=${name}`,
      cookie,
    );
    expect(response.status).toBe(303);
    const session = response.headers
      .getSetCookie()
      .find((entry) => entry.startsWith("__Secure-rb_twitch_session="))
      ?.split(";")[0];
    if (!session) throw new Error("Missing fixture session");
    return session;
  };
  return {
    get,
    post,
    login,
    roles,
    actions,
    privateReaders,
    reads: () => privateReads,
    close() {
      moderation.close();
      chat.close();
      db.close();
    },
  };
}

it("does not turn MemberB's pool access into moderation and keeps every action bound to Ghost with MemberA's grant loaded", async () => {
  const f = await fixture();
  try {
    await f.login("membera");
    const ghost = await f.login("ghost");
    const memberb = await f.login("memberb");
    const viewer = await f.get(`/moderation/${ids.membera}`, memberb);
    expect(twitchModerationSnapshotSchema.parse(await viewer.json()).kind).toBe("viewer");
    expect(f.reads()).toBe(0);
    expect(
      (
        await f.post(`/moderation/${ids.membera}/actions`, memberb, {
          kind: "ban",
          userId: "900",
          reason: "Spam",
        })
      ).status,
    ).toBe(403);
    expect(f.actions).toHaveLength(0);
    expect(
      (
        await f.post(`/moderation/${ids.membera}/actions`, ghost, {
          kind: "ban",
          userId: "900",
          reason: "Spam",
          moderator_id: ids.membera,
        })
      ).status,
    ).toBe(400);
    expect(
      (
        await f.post(
          `/moderation/${ids.membera}/actions`,
          ghost,
          { kind: "clear" },
          "https://attacker.example",
        )
      ).status,
    ).toBe(403);
    expect(
      (
        await f.post(`/moderation/${ids.membera}/actions`, ghost, {
          kind: "ban",
          userId: "900",
          reason: "Spam",
        })
      ).status,
    ).toBe(200);
    expect(f.actions[0]).toMatchObject({ actor: ids.ghost, channel: ids.membera, token: "ghost" });
    expect((await f.get(`/moderation/${ids.membera}?profile=membera`, ghost)).status).toBe(400);
  } finally {
    f.close();
  }
});

it("keeps badge reads behind the verified channel session and rejects actor selectors", async () => {
  const f = await fixture();
  try {
    expect((await f.get(`/badges/${ids.membera}`)).status).toBe(403);
    const membera = await f.login("membera");
    expect((await f.get(`/badges/${ids.ghost}`, membera)).status).toBe(403);
    const memberb = await f.login("memberb");
    const response = await f.get(`/badges/${ids.membera}`, memberb);
    expect(response.status).toBe(200);
    expect(twitchBadgeCatalogueSchema.parse(await response.json()).badges[0]?.title).toBe(
      "Moderator",
    );
    expect((await f.get(`/badges/${ids.membera}?actor=${ids.ghost}`, memberb)).status).toBe(400);
  } finally {
    f.close();
  }
});

it("isolates private queues by actor/channel, closes them on role loss, and cannot approve a held message from another channel", async () => {
  const f = await fixture();
  let stream: ReadableStreamDefaultReader<Uint8Array> | null = null;
  try {
    const ghost = await f.login("ghost");
    const memberb = await f.login("memberb");
    await f.get(`/moderation/${ids.membera}`, ghost);
    const first = f.privateReaders.at(-1);
    if (!first) throw new Error("Missing private reader");
    first.onEvent({
      kind: "hold",
      channelId: ids.membera,
      message: {
        id: "held-secret",
        userId: ids.memberb,
        name: "MemberB",
        text: "PRIVATE held text",
        reason: "automod",
        category: "aggressive",
        heldAt: "2026-09-23T12:00:00Z",
      },
    });
    const privateState = await f.get(`/moderation/${ids.membera}`, ghost);
    expect(await privateState.text()).toContain("PRIVATE held text");
    expect(await (await f.get(`/moderation/${ids.membera}`, memberb)).text()).not.toContain(
      "PRIVATE",
    );
    const publicStream = await f.get(`/events?channelId=${ids.membera}`, ghost);
    stream = publicStream.body?.getReader() ?? null;
    if (!stream) throw new Error("Missing public stream");
    expect(new TextDecoder().decode((await stream.read()).value)).not.toContain("PRIVATE");
    await stream.cancel();
    stream = null;
    expect(
      (
        await f.post(`/moderation/${ids.ghost}/actions`, ghost, {
          kind: "automod",
          messageId: "held-secret",
          decision: "ALLOW",
        })
      ).status,
    ).toBe(403);
    expect(
      (
        await f.post(`/moderation/${ids.membera}/actions`, ghost, {
          kind: "automod",
          messageId: "held-secret",
          decision: "ALLOW",
        })
      ).status,
    ).toBe(200);
    first.onEvent({
      kind: "hold",
      channelId: ids.membera,
      message: {
        id: "held-secret",
        userId: ids.memberb,
        name: "MemberB",
        text: "PRIVATE replay",
        reason: "automod",
        category: "aggressive",
        heldAt: "2026-09-23T12:00:00Z",
      },
    });
    expect(await (await f.get(`/moderation/${ids.membera}`, ghost)).text()).not.toContain(
      "PRIVATE replay",
    );
    f.roles.clear();
    expect(
      twitchModerationSnapshotSchema.parse(
        await (await f.get(`/moderation/${ids.membera}`, ghost)).json(),
      ).kind,
    ).toBe("viewer");
    first.onEvent({
      kind: "hold",
      channelId: ids.membera,
      message: {
        id: "late",
        userId: ids.memberb,
        name: "MemberB",
        text: "PRIVATE late event",
        reason: "automod",
        category: "aggressive",
        heldAt: "2026-09-23T12:00:01Z",
      },
    });
    f.roles.add(`${ids.ghost}:${ids.membera}`);
    expect(await (await f.get(`/moderation/${ids.membera}`, ghost)).text()).not.toContain(
      "PRIVATE late event",
    );
  } finally {
    await stream?.cancel();
    f.close();
  }
});

it("serves the browser's own native emotes even when viewing MemberA and never chooses another grant from selectors", async () => {
  const f = await fixture();
  try {
    const membera = await f.login("membera");
    const ghost = await f.login("ghost");
    const first = chatEmoteCatalogueSchema.parse(
      await (await f.get(`/emotes/${ids.membera}`, ghost)).json(),
    );
    expect(first.emotes.map((entry) => entry.code)).toEqual(["Own_ghost"]);
    const second = chatEmoteCatalogueSchema.parse(
      await (await f.get(`/emotes/${ids.membera}`, membera)).json(),
    );
    expect(second.emotes.map((entry) => entry.code)).toEqual(["Own_membera"]);
    expect((await f.get(`/emotes/${ids.ghost}`, membera)).status).toBe(403);
    expect((await f.get(`/emotes/${ids.membera}?user_id=${ids.membera}`, ghost)).status).toBe(400);
  } finally {
    f.close();
  }
});

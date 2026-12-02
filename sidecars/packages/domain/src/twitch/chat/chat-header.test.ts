import { expect, it } from "bun:test";
import { LedgerActor } from "../../ledger-profile";
import { LedgerResult } from "../../ledger-result";
import { twitchAccountSchema } from "../auth/twitch-auth";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import { createChatHeader, ownerChattersPageSchema, reorderMonitored } from "./chat-header";
import type { ChatHeaderSource } from "./chat-header";

const id = (value: string) => twitchUserIdSchema.parse(value);
const owner = id("1001");
const account: TwitchAuthorizedAccount = {
  account: twitchAccountSchema.parse({
    userId: "1001",
    login: "sampleviewer",
    scopes: ["moderator:read:chatters"],
    expiresAt: 2_000_000_000_000,
    validatedAt: 1_900_000_000_000,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  }),
  identity: {
    userId: owner,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: ["moderator:read:chatters"],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
};

type Reads = { streams: number; avatars: TwitchUserId[][]; roles: number };

function fakeSource(reads: Reads, overrides: Partial<ChatHeaderSource> = {}): ChatHeaderSource {
  return {
    streams: async () => {
      reads.streams++;
      return LedgerResult.ok(
        new Map([
          [
            id("7001"),
            {
              viewers: 42,
              startedAt: "2026-11-13T10:00:00Z",
              title: "Bonus hunt",
              category: "Slots",
            },
          ],
        ]),
      );
    },
    avatars: async (_, users) => {
      reads.avatars.push([...users]);
      return LedgerResult.ok(
        new Map([
          [owner, "https://static-cdn.jtvnw.net/jtv_user_pictures/owner-300x300.png"],
          [id("7001"), "https://evil.example/avatar.png"],
        ]),
      );
    },
    modes: async (_, channel) =>
      LedgerResult.ok({
        channelId: channel,
        slowSeconds: 30,
        followerMinutes: null,
        subscribers: false,
        emotes: true,
        unique: false,
      }),
    chatters: async () =>
      LedgerResult.ok({
        total: 4,
        cursor: null,
        chatters: [
          { userId: owner, login: "sampleviewer", name: "SampleViewer" },
          { userId: id("5005"), login: "crewmod", name: "CrewMod" },
          { userId: id("4004"), login: "membera", name: "MemberA" },
          { userId: id("3003"), login: "viewer", name: "Viewer" },
        ],
      }),
    roleList: async (_, list) => {
      reads.roles++;
      return LedgerResult.ok(new Set(list === "moderators" ? [id("5005")] : [id("4004")]));
    },
    ...overrides,
  };
}

it("reorders added channels only when the order names each of them once", () => {
  const channels = [{ userId: id("7001") }, { userId: id("7002") }, { userId: id("7003") }];
  const moved = reorderMonitored(channels, [id("7003"), id("7001"), id("7002")]);
  expect(moved.ok && moved.value.map((channel) => channel.userId)).toEqual([
    id("7003"),
    id("7001"),
    id("7002"),
  ]);
  for (const order of [
    [id("7003"), id("7001")],
    [id("7003"), id("7003"), id("7001")],
    [id("7003"), id("7001"), id("9999")],
  ]) {
    const refused = reorderMonitored(channels, order);
    expect(!refused.ok && refused.error.code).toBe("chat_conflict");
  }
});

it("shares a status read for 30 seconds, keeps avatars for an hour and draws only Twitch's CDN", async () => {
  let clock = 0;
  const reads: Reads = { streams: 0, avatars: [], roles: 0 };
  const header = createChatHeader(fakeSource(reads), () => clock);
  const first = await header.status(account, [owner, id("7001")]);
  expect(first.ok && first.value.channels).toEqual([
    {
      userId: owner,
      avatarUrl: "https://static-cdn.jtvnw.net/jtv_user_pictures/owner-300x300.png",
      live: null,
    },
    {
      userId: id("7001"),
      avatarUrl: null,
      live: {
        viewers: 42,
        startedAt: "2026-11-13T10:00:00Z",
        title: "Bonus hunt",
        category: "Slots",
      },
    },
  ]);
  await header.status(account, [owner, id("7001")]);
  expect(reads.streams).toBe(1);
  clock = 31_000;
  await header.status(account, [owner, id("7001")]);
  expect(reads.streams).toBe(2);
  // Avatars are not read again within the hour, a new channel's is.
  await header.status(account, [owner, id("7001"), id("7002")]);
  expect(reads.avatars).toEqual([[owner, id("7001")], [id("7002")]]);
});

it("groups chatters by Twitch's lists on the owner's channel and leaves roles out elsewhere", async () => {
  const reads: Reads = { streams: 0, avatars: [], roles: 0 };
  const header = createChatHeader(fakeSource(reads), () => 0);
  const own = await header.chatters(account, owner, null);
  expect(own.ok && ownerChattersPageSchema.parse(own.value)).toMatchObject({
    roles: "listed",
    total: 4,
    chatters: [
      { login: "sampleviewer", role: "broadcaster" },
      { login: "crewmod", role: "moderator" },
      { login: "membera", role: "vip" },
      { login: "viewer", role: "viewer" },
    ],
  });
  await header.chatters(account, owner, null);
  expect(reads.roles).toBe(2);
  const other = await header.chatters(account, id("7001"), null);
  expect(other.ok && other.value.roles).toBe("unlisted");
  expect(other.ok && other.value.chatters[0]).toEqual({
    userId: owner,
    login: "sampleviewer",
    name: "SampleViewer",
  });

  const refused = createChatHeader(
    fakeSource(reads, {
      chatters: async () => LedgerResult.error("access_denied", "Twitch said no."),
    }),
    () => 0,
  );
  const denied = await refused.chatters(account, id("7001"), null);
  expect(!denied.ok && denied.error.message).toContain("only to the channel's broadcaster");
});

it("reads the status of any number of channels in batches of Helix's hundred", async () => {
  const streamBatches: number[] = [];
  const reads: Reads = { streams: 0, avatars: [], roles: 0 };
  const source = fakeSource(reads, {
    streams: async (_, channels) => {
      streamBatches.push(channels.length);
      return LedgerResult.ok(
        new Map([
          [
            id("1250"),
            { viewers: 7, startedAt: "2026-11-13T10:00:00Z", title: "Late", category: "Slots" },
          ],
        ]),
      );
    },
  });
  const header = createChatHeader(source, () => 1_000);
  const channels = Array.from({ length: 250 }, (_, index) => id(String(1001 + index)));
  const status = await header.status(account, channels);
  if (!status.ok) throw new Error(status.error.message);
  expect(status.value.channels).toHaveLength(250);
  expect(streamBatches).toEqual([100, 100, 50]);
  expect(reads.avatars.map((batch) => batch.length)).toEqual([100, 100, 50]);
  expect(status.value.channels.find((channel) => channel.userId === "1250")?.live?.viewers).toBe(7);
});

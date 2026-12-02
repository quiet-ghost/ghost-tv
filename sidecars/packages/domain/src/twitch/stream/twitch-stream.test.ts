import { expect, it } from "bun:test";
import { LedgerActor } from "../../ledger-profile";
import { LedgerResult } from "../../ledger-result";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { TwitchStream, createOwnerStream, twitchStreamSnapshotSchema } from "./twitch-stream";
import type { TwitchStreamCommand, TwitchStreamSource } from "./twitch-stream";

const ownerId = twitchUserIdSchema.parse("1001");

function account(scopes: readonly string[]): TwitchAuthorizedAccount {
  return {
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
      scopes: [...scopes],
      expiresAt: 2_000_000_000_000,
      validatedAt: 0,
      revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
      tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
    },
  };
}

function harness(scopes: readonly string[] = TwitchStream.requestedScopes) {
  let now = Date.parse("2026-11-10T12:00:00Z");
  const reads: string[] = [];
  const acts: TwitchStreamCommand[] = [];
  let release: (() => void) | null = null;
  const source: TwitchStreamSource = {
    channel: async () => {
      reads.push("channel");
      return LedgerResult.ok({
        login: "sampleviewer",
        name: "SampleViewer",
        info: {
          title: "Saturday bonus hunt",
          category: { id: "498566", name: "Slots" },
          tags: ["English"],
          language: "en",
          labels: ["Gambling"],
          brandedContent: false,
        },
        offlineImageUrl: null,
      });
    },
    live: async () => {
      reads.push("live");
      return LedgerResult.ok({
        kind: "live",
        viewers: 128,
        startedAt: "2026-11-10T10:30:00Z",
        thumbnailUrl:
          "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-320x180.jpg",
        previewUrl: "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-640x360.jpg",
      });
    },
    followers: async () => {
      reads.push("followers");
      return LedgerResult.ok(5120);
    },
    subscribers: async () => {
      reads.push("subscribers");
      return LedgerResult.ok({ total: 42, points: 50 });
    },
    poll: async () => {
      reads.push("poll");
      return LedgerResult.ok(null);
    },
    prediction: async () => {
      reads.push("prediction");
      return LedgerResult.error("access_denied", "Twitch did not share your predictions.");
    },
    ads: async () => {
      reads.push("ads");
      return LedgerResult.ok({
        nextAdAt: "2026-11-10T12:20:00.000Z",
        lastAdAt: null,
        durationSeconds: 90,
        prerollFreeSeconds: 600,
        snoozeCount: 3,
        snoozeRefreshAt: null,
      });
    },
    goals: async () => {
      reads.push("goals");
      return LedgerResult.ok([]);
    },
    categories: async (_account, query) => {
      reads.push(`categories:${query}`);
      return LedgerResult.ok([{ id: "498566", name: "Slots" }]);
    },
    act: async (_account, command) => {
      acts.push(command);
      if (command.kind === "clip")
        await new Promise<void>((resolve) => {
          release = resolve;
        });
      return LedgerResult.ok({ message: "Done.", url: null });
    },
  };
  const stream = createOwnerStream({
    source,
    account: async () => LedgerResult.ok(account(scopes)),
    now: () => now,
  });
  return {
    stream,
    reads,
    acts,
    advance: (ms: number) => {
      now += ms;
    },
    release: () => release?.(),
  };
}

it("reads every part of the stream manager in one snapshot, with uptime at the time it was read", async () => {
  const h = harness();
  const snapshot = await h.stream.snapshot();
  if (!snapshot.ok) throw new Error(snapshot.error.message);
  expect(twitchStreamSnapshotSchema.parse(snapshot.value)).toEqual(snapshot.value);
  expect(snapshot.value).toMatchObject({
    channelId: "1001",
    login: "sampleviewer",
    info: { title: "Saturday bonus hunt", labels: ["Gambling"] },
    broadcast: { kind: "ready", value: { kind: "live", viewers: 128, uptimeSeconds: 5400 } },
    followers: { kind: "ready", value: 5120 },
    subscribers: { kind: "ready", value: { total: 42 } },
    poll: { kind: "ready", value: null },
    // One part failing hides only that part.
    prediction: { kind: "unavailable", message: "Twitch did not share your predictions." },
    ads: { kind: "ready", value: { snoozeCount: 3 } },
    goals: { kind: "ready", value: [] },
    // The read began this broadcast's figures, ninety minutes in.
    session: { state: "live", partial: true, currentViewers: "128", viewerGraph: [128] },
    missingScopes: [],
  });
});

it("does not ask Twitch for parts the grant does not allow, and says which permission to grant", async () => {
  const h = harness(["channel:manage:broadcast", "user:read:chat"]);
  const snapshot = await h.stream.snapshot();
  if (!snapshot.ok) throw new Error(snapshot.error.message);
  expect(h.reads.toSorted()).toEqual(["channel", "followers", "live"]);
  expect(snapshot.value.poll).toEqual({
    kind: "unavailable",
    message: "Sign in again to grant polls; ghost-stream did not ask Twitch.",
  });
  expect(snapshot.value.missingScopes).toContain("channel:manage:polls");
  expect(snapshot.value.missingScopes).not.toContain("channel:manage:broadcast");
});

it("coalesces and briefly reuses snapshots, and reads Twitch again after any action", async () => {
  const h = harness();
  await Promise.all([h.stream.snapshot(), h.stream.snapshot()]);
  expect(h.reads.filter((read) => read === "channel")).toHaveLength(1);
  h.advance(4_000);
  await h.stream.snapshot();
  expect(h.reads.filter((read) => read === "channel")).toHaveLength(1);
  await h.stream.act({ kind: "marker", description: "Big win" });
  await h.stream.snapshot();
  expect(h.reads.filter((read) => read === "channel")).toHaveLength(2);
  h.advance(5_001);
  await h.stream.snapshot();
  expect(h.reads.filter((read) => read === "channel")).toHaveLength(3);
});

it("refuses an action the grant does not allow without sending it", async () => {
  const h = harness(["channel:manage:broadcast"]);
  const result = await h.stream.act({
    kind: "poll",
    title: "Next slot?",
    choices: ["Gates", "Sugar"],
    durationSeconds: 60,
  });
  expect(result).toEqual({
    ok: false,
    error: {
      code: "access_denied",
      message:
        "Your Twitch sign-in does not allow polls. Sign in again to grant polls; nothing was sent to Twitch.",
    },
  });
  expect(h.acts).toEqual([]);
});

it("refuses raiding or shouting out the owner's own channel", async () => {
  const h = harness();
  const raid = await h.stream.act({ kind: "raid", login: "SampleViewer" });
  expect(raid.ok || raid.error.code).toBe("invalid_input");
  const shoutout = await h.stream.act({ kind: "shoutout", login: "sampleviewer" });
  expect(shoutout.ok || shoutout.error.message).toContain("shout out your own channel");
  expect(h.acts).toEqual([]);
});

it("sends one action at a time, so a double press never reaches Twitch twice", async () => {
  const h = harness();
  const first = h.stream.act({ kind: "clip" });
  await Promise.resolve();
  await Promise.resolve();
  const second = await h.stream.act({ kind: "clip" });
  expect(second.ok || second.error.message).toContain("still waiting for Twitch");
  h.release();
  expect((await first).ok).toBe(true);
  expect(h.acts).toEqual([{ kind: "clip" }]);
});

it("searches categories once per query for a minute", async () => {
  const h = harness();
  expect(await h.stream.categories("  Slots ")).toEqual({
    ok: true,
    value: [{ id: "498566", name: "Slots" }],
  });
  await h.stream.categories("slots");
  expect(h.reads).toEqual(["categories:slots"]);
  expect((await h.stream.categories("   ")).ok).toBe(false);
});

it("names what each stream-manager permission unlocks", () => {
  expect(TwitchStream.scope("resolve_prediction")).toBe("channel:manage:predictions");
  expect(TwitchStream.feature("moderator:manage:shoutouts")).toBe("shoutouts");
  expect(TwitchStream.feature("user:read:chat")).toBeNull();
});

import { expect, it } from "bun:test";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import {
  createTwitchStreamSessionLog,
  twitchStreamChatterLimit,
  twitchStreamSampleSpacingMs,
  twitchStreamSessionSampleLimit,
  twitchStreamSessionSchema,
} from "./twitch-stream-session";

const owner = twitchUserIdSchema.parse("1001");
const other = twitchUserIdSchema.parse("2002");
const start = Date.parse("2026-11-10T12:00:00Z");
const minute = 60_000;
const live = (viewers: number, startedAt = "2026-11-10T12:00:00Z") =>
  ({ kind: "live", viewers, startedAt }) as const;

it("starts on stream.online, adopts Twitch's start time from the first read, and counts only the owner's channel", () => {
  const log = createTwitchStreamSessionLog();
  const begun: string[] = [];
  log.onBegin((channel) => begun.push(channel));
  expect(log.view(owner, start)).toBeNull();
  log.online(owner, start + 5000);
  // Get Streams has not caught up yet: an offline read does not end a broadcast it never showed.
  log.broadcast(owner, { kind: "offline" }, start + 6000);
  log.broadcast(owner, live(12), start + 30_000);
  log.activity(owner, "gift", 5);
  log.activity(owner, "subscribe", 1);
  log.activity(owner, "resubscribe", 1);
  log.activity(owner, "raid", 34);
  log.activity(owner, "redemption", 1);
  log.activity(other, "cheer", 100);
  const view = log.view(owner, start + minute);
  expect(twitchStreamSessionSchema.nullable().parse(view)).toEqual(view);
  expect(view).toMatchObject({
    state: "live",
    startedAt: "2026-11-10T12:00:00.000Z",
    partial: false,
    currentViewers: "12",
    giftSubs: "5",
    subscriptions: "2",
    raids: "1",
    bits: "0",
  });
  expect(begun).toEqual(["1001"]);
  // The same broadcast's online event delivered again changes nothing.
  log.online(owner, start + 5000);
  expect(log.view(owner, start + minute)?.giftSubs).toBe("5");
  expect(log.view(other, start)).toBeNull();
});

it("keeps an ended broadcast's figures until a new one starts, and never reopens it from a lagging read", () => {
  const log = createTwitchStreamSessionLog();
  log.broadcast(owner, live(10), start);
  log.activity(owner, "cheer", 250);
  log.offline(owner, start + 10 * minute);
  log.broadcast(owner, live(9), start + 11 * minute);
  log.activity(owner, "cheer", 1);
  expect(log.view(owner, start + 12 * minute)).toMatchObject({
    state: "ended",
    bits: "250",
    currentViewers: "—",
    peakViewers: "10",
  });
  log.online(owner, start + 60 * minute);
  expect(log.view(owner, start + 60 * minute)).toMatchObject({
    state: "live",
    bits: "0",
    peakViewers: "—",
    averageViewers: "—",
    viewerGraph: [],
  });
  log.broadcast(owner, live(3, "2026-11-10T12:59:30Z"), start + 60 * minute);
  // A read naming another broadcast (the stream restarted while no event arrived) also starts over.
  log.broadcast(owner, live(4, "2026-11-10T14:00:00Z"), start + 121 * minute);
  expect(log.view(owner, start + 121 * minute)).toMatchObject({
    startedAt: "2026-11-10T14:00:00.000Z",
    partial: false,
    viewerGraph: [4],
  });
});

it("averages every viewer read, spaces graph points, and merges points past the limit keeping peaks", () => {
  const log = createTwitchStreamSessionLog();
  log.broadcast(owner, live(10), start);
  // A burst of re-reads is one point on the graph but every read counts in the average.
  log.broadcast(owner, live(20), start + 1000);
  log.broadcast(owner, live(30), start + twitchStreamSampleSpacingMs);
  expect(log.view(owner, start + minute)).toMatchObject({
    viewerGraph: [10, 30],
    averageViewers: "20",
    peakViewers: "30",
  });
  for (let index = 0; index < twitchStreamSessionSampleLimit * 3; index++)
    log.broadcast(owner, live(index === 700 ? 9000 : 50), start + (index + 2) * 30_000);
  const view = log.view(owner, start + 2000 * 30_000);
  expect(view?.viewerGraph.length).toBeLessThanOrEqual(twitchStreamSessionSampleLimit);
  expect(view?.viewerGraph).toContain(9000);
  expect(view?.graphPeak).toBe(9000);
  expect(view?.peakViewers).toBe("9,000");
});

it("counts distinct chatters up to its bound and messages per minute over the last five minutes", () => {
  const log = createTwitchStreamSessionLog();
  log.chat(owner, "before-live", start);
  log.broadcast(owner, live(10), start);
  for (let index = 0; index < 30; index++)
    log.chat(owner, `user-${index % 3}`, start + index * 1000);
  log.chat(other, "elsewhere", start);
  // Thirty messages in the first minute: no inflated rate from a short window.
  expect(log.view(owner, start + 30_000)).toMatchObject({
    chatters: "3",
    messagesPerMinute: "30",
  });
  // Ten minutes later only recent minutes count.
  for (let index = 0; index < 10; index++) log.chat(owner, "user-0", start + 10 * minute + index);
  expect(log.view(owner, start + 10 * minute + 30_000)?.messagesPerMinute).toBe("2.2");
  for (let index = 0; index < twitchStreamChatterLimit + 5; index++)
    log.chat(owner, `viewer-${index}`, start + 11 * minute);
  expect(log.view(owner, start + 11 * minute)?.chatters).toBe("50,000+");
  log.offline(owner, start + 20 * minute);
  // Ended: the whole broadcast's rate.
  expect(log.view(owner, start + 30 * minute)?.messagesPerMinute).toBe(
    Math.round((40 + twitchStreamChatterLimit + 5) / 20).toLocaleString("en-US"),
  );
});

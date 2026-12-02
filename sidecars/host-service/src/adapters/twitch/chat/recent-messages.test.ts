import { expect, it } from "bun:test";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  RecentMessages,
  createRecentMessagesSource,
  recentMessagesLimits,
} from "./recent-messages";

const channel = twitchUserIdSchema.parse("1001");
const privmsg = (id: string, at: number, text: string, extra = "") =>
  `@badge-info=subscriber/14;badges=subscriber/12;color=#FF7F50;display-name=Viewer;emotes=25:0-4;id=${id};login=viewer;room-id=1001;tmi-sent-ts=${at};user-id=3003${extra} :viewer!viewer@viewer.tmi.twitch.tv PRIVMSG #sampleviewer :${text}`;

it("reads recent chat lines as chat messages, oldest first, without deleted ones or other lines", () => {
  const at = Date.parse("2026-11-10T11:00:00.000Z");
  const lines = [
    privmsg("r1", at, "Kappa hello"),
    privmsg("r2", at + 1000, "removed later", ";rm-deleted=1"),
    "@room-id=1001;tmi-sent-ts=1 :tmi.twitch.tv CLEARCHAT #sampleviewer",
    `@badges=;color=;display-name=Gifter;id=r3;login=gifter;msg-id=resub;room-id=1001;system-msg=Gifter\\ssubscribed\\sfor\\s3\\smonths;tmi-sent-ts=${at + 2000};user-id=3004 :tmi.twitch.tv USERNOTICE #sampleviewer :hi @viewer`,
    privmsg("r4", at + 3000, "other room", ";room-id=999").replace("room-id=1001;", ""),
    "not an irc line",
    privmsg("r5", Number.NaN, "no time"),
  ];
  const messages = RecentMessages.parse(lines, channel);
  expect(messages.map((message) => message.id)).toEqual(["r1", "r3"]);
  expect(messages[0]).toMatchObject({
    login: "viewer",
    receivedAt: "2026-11-10T11:00:00.000Z",
    badges: [{ setId: "subscriber", version: "12", months: 14 }],
    parts: [
      { kind: "emote", text: "Kappa", id: "25" },
      { kind: "text", text: " hello" },
    ],
  });
  // A login seen earlier in the lines reads as a mention.
  expect(messages[1]?.notice).toMatchObject({ type: "resub" });
  expect(messages[1]?.parts).toContainEqual({
    kind: "mention",
    userId: twitchUserIdSchema.parse("3003"),
    text: "@viewer",
  });
  // Only the newest 800 lines are read.
  const many = Array.from({ length: 900 }, (_, index) => privmsg(`m${index}`, at + index, "x"));
  const kept = RecentMessages.parse(many, channel);
  expect(kept).toHaveLength(recentMessagesLimits.lines);
  expect(kept[0]?.id).toBe("m100");
});

it("asks with its own User-Agent and no token, and gives up on errors, oversized bodies and timeouts", async () => {
  const requests: Request[] = [];
  let answer: () => Response = () =>
    Response.json({
      messages: [privmsg("r1", Date.parse("2026-11-10T11:00:00.000Z"), "hi")],
      error: null,
    });
  const source = createRecentMessagesSource(async (request) => {
    requests.push(request);
    return answer();
  });
  const read = await source.read(channel, "sampleviewer");
  expect(read.ok && read.value.map((message) => message.id)).toEqual(["r1"]);
  const [request] = requests;
  expect(request?.url).toBe(
    "https://recent-messages.robotty.de/api/v2/recent-messages/sampleviewer?limit=800",
  );
  expect(request?.headers.get("user-agent")).toBe("ghost-stream/1.0 (chat history)");
  expect(request?.headers.get("authorization")).toBeNull();
  expect([...(request?.headers.keys() ?? [])].toSorted()).toEqual(["accept", "user-agent"]);

  answer = () => new Response("busy", { status: 503 });
  expect((await source.read(channel, "sampleviewer")).ok).toBe(false);
  answer = () => new Response("{not json");
  expect((await source.read(channel, "sampleviewer")).ok).toBe(false);
  answer = () => new Response("x".repeat(recentMessagesLimits.bytes + 1));
  expect((await source.read(channel, "sampleviewer")).ok).toBe(false);
  const timedOut = createRecentMessagesSource(async () => {
    throw new DOMException("The operation timed out.", "TimeoutError");
  });
  expect((await timedOut.read(channel, "sampleviewer")).ok).toBe(false);
  // A login that is not a Twitch login never reaches the network.
  const before = requests.length;
  expect((await source.read(channel, "../etc")).ok).toBe(false);
  expect(requests).toHaveLength(before);
});

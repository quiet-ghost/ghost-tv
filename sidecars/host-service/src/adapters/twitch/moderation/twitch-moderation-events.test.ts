import { expect, it } from "bun:test";
import { chatSanction } from "./twitch-moderation-events";
import type { EventSubNotification } from "../eventsub/eventsub-session";

it("normalizes private EventSub groups through a real Bun WebSocket while preserving the moderator actor", async () => {
  const child = Bun.spawn(
    [process.execPath, "--no-env-file", "scripts/fixtures/smoke-twitch-moderation-events.ts"],
    { env: { PATH: process.env["PATH"] ?? "" }, stdout: "pipe", stderr: "pipe", timeout: 10_000 },
  );
  const [code, stdout, stderr] = await Promise.all([
    child.exited,
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
  ]);
  if (code !== 0) throw new Error(`Private EventSub fixture exited ${code}: ${stdout}\n${stderr}`);
  expect(stderr).toBe("");
  expect(stdout).toContain("PASS: private EventSub actor");
}, 15_000);

type Sanctioned = {
  readonly user_id: string;
  readonly user_login: string;
  readonly user_name: string;
  readonly reason: string | null;
};
/** The parts of a `channel.moderate` event that differ by action. */
type ModerateFields = {
  readonly ban?: Sanctioned;
  readonly timeout?: Sanctioned & { readonly expires_at: string };
  readonly slow?: { readonly wait_time_seconds: number };
};
const sanctioned = { user_id: "3003", user_login: "membera", user_name: "MemberA" };
const moderate = (action: string, fields: ModerateFields): EventSubNotification => ({
  request: {
    type: "channel.moderate",
    version: "2",
    condition: { broadcaster_user_id: "1001", moderator_user_id: "1001" },
  },
  messageId: "m",
  timestamp: "2026-11-13T12:00:00.000Z",
  phase: "live",
  event: {
    broadcaster_user_id: "1001",
    moderator_user_name: "SampleViewer",
    action,
    ban: null,
    timeout: null,
    ...fields,
  },
});

it("reads timeouts and bans for chat, with the timeout's length from its expiry", () => {
  const now = Date.parse("2026-11-13T12:00:00.000Z");
  expect(
    chatSanction(
      moderate("timeout", {
        timeout: { ...sanctioned, reason: "", expires_at: "2026-11-13T12:10:00.400Z" },
      }),
      now,
    ),
  ).toMatchObject({
    channelId: "1001",
    moderated: {
      kind: "timeout",
      userId: "3003",
      login: "membera",
      name: "MemberA",
      seconds: 600,
      moderator: "SampleViewer",
      reason: null,
    },
  });
  expect(
    chatSanction(moderate("ban", { ban: { ...sanctioned, reason: "spam" } }), now),
  ).toMatchObject({
    moderated: { kind: "ban", name: "MemberA", reason: "spam" },
  });
  expect(chatSanction(moderate("slow", { slow: { wait_time_seconds: 3 } }), now)).toBeNull();
  // A timeout without its user, or with an unreadable expiry, is left out rather than guessed.
  expect(chatSanction(moderate("timeout", {}), now)).toBeNull();
  expect(
    chatSanction(
      moderate("timeout", { timeout: { ...sanctioned, reason: null, expires_at: "soon" } }),
      now,
    ),
  ).toBeNull();
  // Other feeds' notifications are not moderation.
  expect(
    chatSanction(
      {
        ...moderate("ban", { ban: { ...sanctioned, reason: null } }),
        request: { type: "automod.message.update", version: "2", condition: {} },
      },
      now,
    ),
  ).toBeNull();
});

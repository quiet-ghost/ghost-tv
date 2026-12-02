import { expect, it } from "bun:test";
import { chatMessageStyle, chatNotification } from "./twitch-eventsub";
import type { ChatNotificationPayload } from "./twitch-eventsub";

it("receives real WebSocket fixture events through Twurple on Bun without acting as the broadcaster", async () => {
  const child = Bun.spawn(
    [process.execPath, "--no-env-file", "scripts/fixtures/smoke-twitch-eventsub.ts"],
    {
      env: { PATH: process.env["PATH"] ?? "" },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 10_000,
    },
  );
  const [code, stdout, stderr] = await Promise.all([
    child.exited,
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
  ]);
  if (code !== 0) throw new Error(`EventSub fixture exited ${code}: ${stdout}\n${stderr}`);
  expect({ code, stderr }).toEqual({ code: 0, stderr: "" });
  expect(stdout).toContain("PASS: Twurple/Bun WebSocket");
}, 15_000);

const notification = (fields: Partial<ChatNotificationPayload>): ChatNotificationPayload => ({
  broadcaster_user_id: "202",
  chatter_user_id: "101",
  chatter_user_login: "ghost",
  chatter_user_name: "Ghost",
  color: "#ff0000",
  badges: [{ set_id: "subscriber", id: "12" }],
  system_message: "",
  message_id: "notice-1",
  message: { text: "", fragments: [] },
  notice_type: "sub",
  ...fields,
});

it("reads chat notifications as notice rows and leaves out gifts inside a community gift", () => {
  expect(
    chatNotification(
      notification({
        notice_type: "announcement",
        announcement: { color: "PURPLE" },
        message: { text: "Giveaway at 9", fragments: [{ type: "text", text: "Giveaway at 9" }] },
      }),
    ),
  ).toMatchObject({
    id: "notice-1",
    text: "Giveaway at 9",
    parts: [{ kind: "text", text: "Giveaway at 9" }],
    notice: { type: "announcement", color: "purple" },
    badges: [{ setId: "subscriber", version: "12" }],
  });
  // An unknown colour falls back to the channel's own accent rather than dropping the announcement.
  expect(
    chatNotification(
      notification({ notice_type: "announcement", announcement: { color: "TEAL" } }),
    ),
  ).toMatchObject({ notice: { type: "announcement", color: "primary" } });
  expect(
    chatNotification(
      notification({
        notice_type: "shared_chat_resub",
        system_message: "Ghost subscribed for 12 months!",
        source_broadcaster_user_id: "303",
        source_broadcaster_user_name: "Other",
      }),
    ),
  ).toMatchObject({
    notice: { type: "resub", system: "Ghost subscribed for 12 months!" },
    source: { channelId: "303", name: "Other" },
  });
  expect(
    chatNotification(
      notification({ notice_type: "sub_gift", sub_gift: { community_gift_id: "gift-1" } }),
    ),
  ).toBeNull();
  expect(
    chatNotification(
      notification({ notice_type: "sub_gift", sub_gift: { community_gift_id: null } }),
    ),
  ).toMatchObject({ notice: { type: "sub_gift" } });
  expect(chatNotification(notification({ notice_type: "brand_new_kind" }))).toMatchObject({
    notice: { type: "other" },
    color: "#ff0000",
  });
  expect(chatNotification(notification({ color: "" }))).toMatchObject({ color: null });
  expect(chatNotification(notification({ system_message: "x".repeat(1001) }))).toBeUndefined();
});

it("keeps Twitch's message types as styles and plain text as none", () => {
  expect(chatMessageStyle("channel_points_highlighted")).toBe("highlighted");
  expect(chatMessageStyle("user_intro")).toBe("intro");
  expect(chatMessageStyle("power_ups_gigantified_emote")).toBe("gigantified");
  expect(chatMessageStyle("text")).toBeUndefined();
});

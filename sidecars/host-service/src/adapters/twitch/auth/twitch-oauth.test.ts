import { expect, it } from "bun:test";
import { createTwitchOAuthSource } from "./twitch-oauth";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

it("accepts documented send receipts with omitted nullable fields without retrying a confirmed send", async () => {
  const actor = twitchUserIdSchema.parse("101");
  let calls = 0;
  const source = createTwitchOAuthSource(
    async () => {
      calls++;
      return Response.json({ data: [{ message_id: "sent-1", is_sent: true }] });
    },
    {
      clientId: "app",
      clientSecret: "fixture",
      redirectUri: "http://localhost/api/twitch/callback",
    },
  );
  expect(await source.send("fixture-token", actor, { channelId: actor, message: "Hello" })).toEqual(
    { ok: true, value: { kind: "sent", messageId: "sent-1" } },
  );
  expect(calls).toBe(1);
  const dropped = createTwitchOAuthSource(
    async () =>
      Response.json({
        data: [
          { is_sent: false, drop_reason: { code: "automod_held", message: "Held for review" } },
        ],
      }),
    {
      clientId: "app",
      clientSecret: "fixture",
      redirectUri: "http://localhost/api/twitch/callback",
    },
  );
  expect(
    await dropped.send("fixture-token", actor, { channelId: actor, message: "Hello" }),
  ).toEqual({
    ok: true,
    value: { kind: "dropped", code: "automod_held", message: "Held for review" },
  });
});

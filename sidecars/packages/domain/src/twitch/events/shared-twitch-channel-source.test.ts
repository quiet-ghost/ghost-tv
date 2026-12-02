import { expect, it } from "bun:test";
import { createSharedTwitchChannelSource } from "./shared-twitch-channel-source";
import type { TwitchChannelSource } from "./twitch-channel-source";
import { twitchChannelEventSchema } from "./twitch-channel-event";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
const account = async () => LedgerResult.error<never>("access_denied", "Unused fixture grant");

it("shares one owner feed while calls and giveaways subscribe and close independently", async () => {
  const feeds: Parameters<TwitchChannelSource["connect"]>[0][] = [];
  let closed = 0;
  const source = createSharedTwitchChannelSource({
    connect(input) {
      feeds.push(input);
      input.onState("live");
      return {
        async close() {
          closed++;
        },
      };
    },
  });
  const channelId = twitchUserIdSchema.parse("101");
  const calls: string[] = [];
  const giveaways: string[] = [];
  const states: string[] = [];
  const first = source.connect({
    channelId,
    account,
    onEvent: (event) => calls.push(event.order.id),
    onState: () => undefined,
  });
  const second = source.connect({
    channelId,
    account,
    onEvent: (event) => giveaways.push(event.order.id),
    onState: (state) => states.push(state),
  });
  expect(feeds).toHaveLength(1);
  expect(states).toEqual(["live"]);
  const event = twitchChannelEventSchema.parse({
    kind: "message",
    channelId,
    sourceChannelId: channelId,
    viewerId: "900",
    name: "Viewer",
    text: "!join",
    order: { at: "2026-09-28T12:00:00.123456789Z", id: "message-1" },
  });
  feeds[0]?.onEvent(event);
  await first.close();
  feeds[0]?.onEvent({ ...event, order: { ...event.order, id: "message-2" } });
  expect(calls).toEqual(["message-1"]);
  expect(giveaways).toEqual(["message-1", "message-2"]);
  expect(closed).toBe(0);
  await second.close();
  await second.close();
  expect(closed).toBe(1);
});

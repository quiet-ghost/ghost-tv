import { expect, it } from "bun:test";
import { GameCallMatcher } from "./game-call-matcher";
import { GameCallRules } from "./game-call-rules";
import { twitchUserIdSchema } from "../auth/twitch-identity";

it("accepts unindexed calls immediately and groups normalized names without a catalogue link", () => {
  const channel = twitchUserIdSchema.parse("101");
  const pool = GameCallRules.create(channel, crypto.randomUUID(), "2026-09-23T10:00:00.000000000Z");
  const catalog = GameCallMatcher.index({ items: [], refreshedAt: null });
  expect(GameCallMatcher.match("Wanted Dead or a Wild", pool, catalog)).toEqual({
    kind: "matched",
    game: { kind: "custom", key: "custom:wanted dead or a wild", title: "Wanted Dead or a Wild" },
  });
  expect(GameCallMatcher.match("  ＷＡＮＴＥＤ dead-or-a-wild  ", pool, catalog)).toMatchObject({
    kind: "matched",
    game: { key: "custom:wanted dead or a wild" },
  });
});

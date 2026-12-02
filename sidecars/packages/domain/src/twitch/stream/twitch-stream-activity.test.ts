import { expect, it } from "bun:test";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import {
  TwitchStreamActivityText,
  createTwitchStreamActivityLog,
  twitchStreamActivityLimit,
  twitchStreamActivityMessageLimit,
  twitchStreamActivitySchema,
} from "./twitch-stream-activity";
import type { TwitchStreamActivity } from "./twitch-stream-activity";

const owner = twitchUserIdSchema.parse("1001");
const other = twitchUserIdSchema.parse("2002");
const start = Date.parse("2026-11-10T12:00:00Z");
const item = (id: string, second: number): TwitchStreamActivity => ({
  id,
  kind: "follow",
  at: new Date(start + second * 1000).toISOString(),
  actor: `Viewer${id}`,
  detail: "Followed",
  message: null,
});
const ids = (items: readonly TwitchStreamActivity[]) => items.map((entry) => entry.id);

it("keeps activity newest first, even when Twitch delivers it out of order", () => {
  const log = createTwitchStreamActivityLog();
  expect(log.add(owner, item("a", 1))).toBe(true);
  expect(log.add(owner, item("c", 3))).toBe(true);
  expect(log.add(owner, item("b", 2))).toBe(true);
  // Same moment: the later arrival goes after.
  expect(log.add(owner, item("b2", 2))).toBe(true);
  expect(ids(log.list(owner))).toEqual(["c", "b", "b2", "a"]);
});

it("keeps each EventSub message once", () => {
  const log = createTwitchStreamActivityLog();
  log.add(owner, item("a", 1));
  expect(log.add(owner, { ...item("a", 5), detail: "Again" })).toBe(false);
  expect(log.list(owner)).toEqual([item("a", 1)]);
});

it("keeps only the latest fifty, and an older or redelivered item stays out", () => {
  const log = createTwitchStreamActivityLog();
  for (let second = 0; second < 60; second++) log.add(owner, item(`m${second}`, second));
  const kept = log.list(owner);
  expect(kept).toHaveLength(twitchStreamActivityLimit);
  expect(kept[0]?.id).toBe("m59");
  expect(kept.at(-1)?.id).toBe("m10");
  expect(log.add(owner, item("late", 0))).toBe(false);
  expect(log.add(owner, item("m3", 3))).toBe(false);
  expect(log.list(owner)).toEqual(kept);
});

it("forgets the previous channel when another owner signs in", () => {
  const log = createTwitchStreamActivityLog();
  log.add(owner, item("a", 1));
  expect(log.list(other)).toEqual([]);
  log.add(other, item("b", 2));
  expect(ids(log.list(other))).toEqual(["b"]);
  expect(log.list(owner)).toEqual([]);
});

it("bounds user text and names tiers", () => {
  expect(TwitchStreamActivityText.message("  ")).toBeNull();
  expect(TwitchStreamActivityText.message(" hi ")).toBe("hi");
  const long = TwitchStreamActivityText.message("🎰".repeat(400));
  expect(long?.length).toBeLessThanOrEqual(twitchStreamActivityMessageLimit);
  expect(long?.endsWith("🎰…")).toBe(true);
  expect(twitchStreamActivitySchema.safeParse({ ...item("a", 1), message: long }).success).toBe(
    true,
  );
  expect(TwitchStreamActivityText.tier("2000")).toBe("Tier 2");
  expect(TwitchStreamActivityText.plural(1, "bit", "bits")).toBe("1 bit");
  expect(TwitchStreamActivityText.plural(1500, "bit", "bits")).toBe("1,500 bits");
});

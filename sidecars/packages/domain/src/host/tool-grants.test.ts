import { expect, it } from "bun:test";
import { ToolGrants, toolGrantsSchema } from "./tool-grants.ts";

it("normalizes grants into canonical order without duplicates, adding history.read for imports", () => {
  expect(ToolGrants.normalize(["imports", "hunts", "hunts"])).toEqual([
    "hunts",
    "history.read",
    "imports",
  ]);
  expect(toolGrantsSchema.parse(["widgets", "giveaways"])).toEqual(["giveaways", "widgets"]);
  expect(toolGrantsSchema.safeParse(["moderation"]).success).toBe(false);
});

it("lets a pairing manager delegate only grants it holds", () => {
  const manager = ToolGrants.normalize(["pairings.manage", "hunts"]);
  expect(ToolGrants.delegable(manager, ["hunts"])).toBe(true);
  expect(ToolGrants.delegable(manager, ["hunts", "giveaways"])).toBe(false);
});

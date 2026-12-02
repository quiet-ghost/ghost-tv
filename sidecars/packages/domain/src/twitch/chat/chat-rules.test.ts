import { expect, it } from "bun:test";
import { chatPreferencesSchema } from "./chat-preferences";
import { ChatRules } from "./chat-rules";

it("matches literal words, exact usernames and safe regexes while preserving ignore precedence", () => {
  const preferences = chatPreferencesSchema.parse({
    highlights: [
      { id: "word", matcher: { kind: "word", value: "win" }, color: "#445566", sound: true },
      { id: "regex", matcher: { kind: "regex", value: "(a+)+$" }, color: "#665544", sound: false },
    ],
    ignores: [{ id: "bot", matcher: { kind: "user", value: "nightbot" }, action: "hide" }],
  });
  const result = ChatRules.compile(preferences);
  if (!result.ok) throw new Error(result.error.message);
  expect(result.value.classify({ login: "viewer", text: "WIN!" })).toEqual({
    ignore: "none",
    highlight: { color: "#445566", sound: true },
  });
  expect(result.value.classify({ login: "viewer", text: "window" }).highlight).toBeNull();
  expect(result.value.classify({ login: "NIGHTBOT", text: "win" })).toEqual({
    ignore: "hide",
    highlight: null,
  });
  expect(result.value.classify({ login: "nightbot_fan", text: "win" }).ignore).toBe("none");
  expect(
    result.value.classify({ login: "viewer", text: `${"a".repeat(20000)}!` }).highlight,
  ).toBeNull();
});

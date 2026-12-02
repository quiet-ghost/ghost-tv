import { expect, it } from "bun:test";
import { ChatPreferences, chatPreferencesSchema } from "./chat-preferences";

it("starts with dense readable chat and opt-in logs, rejecting malformed customization", () => {
  const preferences = ChatPreferences.defaults();
  expect(preferences.appearance.theme.kind).toBe("dark");
  expect(preferences.appearance.fontSize).toBe(13);
  expect(preferences.appearance.timestamps).toBe(true);
  expect(preferences.logging).toEqual({
    kind: "off",
    retentionDays: 7,
    limit: "1gb",
    channels: { kind: "all", except: [] },
  });
  expect(preferences.recentMessages).toBe(true);
  expect(
    chatPreferencesSchema.safeParse({
      ...preferences,
      appearance: { ...preferences.appearance, fontSize: 100 },
    }).success,
  ).toBe(false);
  expect(
    chatPreferencesSchema.safeParse({
      ...preferences,
      highlights: [
        {
          id: "fixture",
          matcher: { kind: "regex", value: "[", caseSensitive: false },
          color: "#553355",
          sound: true,
        },
      ],
    }).success,
  ).toBe(false);
});

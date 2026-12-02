import { expect, it } from "bun:test";
import { ChatSearch } from "./chat-search";

it("combines quoted text and exact user/channel predicates with negation and bounded regex", () => {
  const result = ChatSearch.compile(
    'from:ghost in:channel "hello world" !badge:moderator regex:world$',
  );
  if (!result.ok) throw new Error(result.error.message);
  const message = {
    login: "Ghost",
    channel: "channel",
    text: "Hello world",
    badges: [],
    highlighted: false,
    nativeEmote: false,
  };
  expect(result.value.matches(message)).toBe(true);
  expect(result.value.matches({ ...message, login: "ghost2" })).toBe(false);
  expect(result.value.matches({ ...message, badges: ["moderator"] })).toBe(false);
  expect(ChatSearch.compile('"unfinished').ok).toBe(false);
  expect(ChatSearch.compile("regex:[").ok).toBe(false);
});

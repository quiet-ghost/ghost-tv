import { RE2JS, RE2Set } from "re2js";
import { LedgerResult } from "../../ledger-result";

export type ChatSearchSubject = {
  readonly text: string;
  readonly login: string;
  readonly channel: string;
  readonly highlighted: boolean;
  readonly badges: readonly string[];
  readonly nativeEmote: boolean;
};
export type ChatSearch = { matches(message: ChatSearchSubject): boolean };
const error = (message: string) => LedgerResult.error<never>("invalid_input", message);

/** Bounded AND search supports quoted text, !negation, from:/in:/badge:/has:/is: and safe regex:. */
export const ChatSearch = {
  all: { matches: () => true } satisfies ChatSearch,
  compile(input: string): LedgerResult<ChatSearch> {
    if (input.length > 500) return error("Chat searches are limited to 500 characters.");
    const tokens: string[] = [];
    let token = "",
      quoted = false;
    for (const character of input.trim()) {
      if (character === '"') {
        quoted = !quoted;
        continue;
      }
      if (/\s/.test(character) && !quoted) {
        if (token) tokens.push(token);
        token = "";
      } else token += character;
    }
    if (quoted) return error("Close the quotation mark in your chat search.");
    if (token) tokens.push(token);
    if (tokens.length > 20) return error("Use at most 20 chat search terms.");
    const checks: ((message: ChatSearchSubject) => boolean)[] = [];
    for (const original of tokens) {
      const negated = original.startsWith("!") || original.startsWith("-");
      const text = negated ? original.slice(1) : original;
      const colon = text.indexOf(":");
      const key = colon >= 0 ? text.slice(0, colon).toLowerCase() : "";
      const value = colon >= 0 ? text.slice(colon + 1) : text;
      const normalized = value.toLowerCase().replace(/^[@#]/, "");
      let matches: (message: ChatSearchSubject) => boolean;
      if (key === "from") matches = (message) => message.login.toLowerCase() === normalized;
      else if (key === "in")
        matches = (message) => message.channel.toLowerCase().replace(/^#/, "") === normalized;
      else if (key === "badge") matches = (message) => message.badges.includes(normalized);
      else if (key === "is") {
        if (normalized === "highlight" || normalized === "mention")
          matches = (message) => message.highlighted;
        else if (normalized === "mod")
          matches = (message) =>
            message.badges.includes("moderator") || message.badges.includes("broadcaster");
        else if (normalized === "sub")
          matches = (message) =>
            message.badges.includes("subscriber") || message.badges.includes("founder");
        else return error("Supported is: filters are highlight, mention, mod and sub.");
      } else if (key === "has") {
        if (normalized === "link") matches = (message) => /https?:\/\/\S+/i.test(message.text);
        else if (normalized === "emote") matches = (message) => message.nativeEmote;
        else return error("Supported has: filters are link and emote (native Twitch fragments).");
      } else if (key === "regex") {
        try {
          if (!value || value.length > 250 || RE2JS.compile(value).programSize() > 2000)
            return error("Use a smaller RE2 expression for regex: searches.");
          const compiled = new RE2Set(RE2Set.UNANCHORED, RE2JS.CASE_INSENSITIVE, 64 * 1024);
          compiled.add(value);
          compiled.compile();
          matches = (message) => compiled.match(message.text).length > 0;
        } catch {
          return error("The regex: expression is invalid or unsupported. Use RE2 syntax.");
        }
      } else {
        const literal = text.toLowerCase();
        matches = (message) => message.text.toLowerCase().includes(literal);
      }
      checks.push(negated ? (message) => !matches(message) : matches);
    }
    return LedgerResult.ok({ matches: (message) => checks.every((check) => check(message)) });
  },
} as const;

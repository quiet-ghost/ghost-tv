import { RE2JS, RE2Set } from "re2js";
import type { ChatMatcher, ChatPreferences } from "./chat-preferences";
import { LedgerResult } from "../../ledger-result";

/** Subjects must retain immutable identity so message classification can be shared across splits. */
export type ChatRuleSubject = { readonly login: string; readonly text: string };
export type ChatClassification = {
  readonly ignore: "none" | "hide" | "dim";
  readonly highlight: { readonly color: string; readonly sound: boolean } | null;
};
export type ChatRules = { classify(subject: ChatRuleSubject): ChatClassification };

function compileMatcher(matcher: ChatMatcher): (subject: ChatRuleSubject) => boolean {
  if (matcher.kind === "user") return (subject) => subject.login.toLowerCase() === matcher.value;
  if (matcher.kind === "contains") {
    const value = matcher.caseSensitive ? matcher.value : matcher.value.toLowerCase();
    return (subject) =>
      (matcher.caseSensitive ? subject.text : subject.text.toLowerCase()).includes(value);
  }
  const set = new RE2Set(
    RE2Set.UNANCHORED,
    matcher.caseSensitive ? 0 : RE2JS.CASE_INSENSITIVE,
    64 * 1024,
  );
  set.add(
    matcher.kind === "word"
      ? `(?:^|[^\\p{L}\\p{N}_])${RE2JS.quote(matcher.value)}(?:$|[^\\p{L}\\p{N}_])`
      : matcher.value,
  );
  set.compile();
  return (subject) => set.match(subject.text).length > 0;
}

/** Rule order is intentional: first matching ignore/highlight wins, hidden messages never notify. */
export const ChatRules = {
  compile(preferences: ChatPreferences): LedgerResult<ChatRules> {
    try {
      const highlights = preferences.highlights
        .filter((rule) => rule.enabled)
        .map((rule) => ({ rule, matches: compileMatcher(rule.matcher) }));
      const ignores = preferences.ignores
        .filter((rule) => rule.enabled)
        .map((rule) => ({ rule, matches: compileMatcher(rule.matcher) }));
      const cache = new WeakMap<ChatRuleSubject, ChatClassification>();
      return LedgerResult.ok({
        classify(subject) {
          const known = cache.get(subject);
          if (known) return known;
          const ignored = ignores.find((entry) => entry.matches(subject));
          const highlighted =
            ignored?.rule.action === "hide"
              ? undefined
              : highlights.find((entry) => entry.matches(subject));
          const result: ChatClassification = {
            ignore: ignored?.rule.action ?? "none",
            highlight: highlighted
              ? { color: highlighted.rule.color, sound: highlighted.rule.sound }
              : null,
          };
          cache.set(subject, result);
          return result;
        },
      });
    } catch {
      return LedgerResult.error(
        "invalid_input",
        "Chat rules could not be compiled. Check the expressions in Highlights and Ignores, then save again.",
      );
    }
  },
} as const;

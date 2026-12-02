/**
 * A saved-log text search as SQLite FTS5 reads it. Raw input never reaches FTS5's query syntax: each whitespace-
 * separated word with a letter or digit becomes a quoted phrase matched as a prefix (`"max"* "win"*`: both words, in
 * any order, each a word start), so `"`, `*`, `-`, `NEAR(`, `AND` or `:` are only text. Words without a letter or digit
 * (`!!!`, `<3`), which the index does not hold, are matched as substrings of the remaining rows instead.
 */
export type ChatLogTextQuery = {
  /** The FTS5 MATCH expression; null when no word can use the index. */
  readonly match: string | null;
  /** Words matched as substrings (`LIKE`), already escaped for `ESCAPE '\'`. */
  readonly contains: readonly string[];
};

const indexed = /[\p{L}\p{N}]/u;
const like = (value: string) => `%${value.replace(/[\\%_]/g, "\\$&")}%`;

export const ChatLogTextQuery = {
  /** Up to 300 characters (`chatLogQuerySchema`); at most 16 words are used, which keeps a query cheap. */
  parse(query: string): ChatLogTextQuery {
    const words = query
      .split(/\s+/)
      .filter((word) => word.length > 0)
      .slice(0, 16);
    const phrases = words
      .filter((word) => indexed.test(word))
      .map((word) => `"${word.replaceAll('"', '""')}"*`);
    return {
      match: phrases.length ? phrases.join(" ") : null,
      contains: words.filter((word) => !indexed.test(word)).map(like),
    };
  },
} as const;

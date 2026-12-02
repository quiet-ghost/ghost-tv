/**
 * One Twitch IRC line (IRCv3 message tags, RFC 1459 framing): `@tags :prefix COMMAND params :trailing`. The trailing
 * parameter, when present, is the last of `params`. Tag values are unescaped as IRCv3 defines; an empty or valueless
 * tag reads as "".
 */
export type IrcMessage = {
  readonly tags: ReadonlyMap<string, string>;
  /** The prefix's nick (`nick!user@host`), or its server name; null without a prefix. */
  readonly source: string | null;
  readonly command: string;
  readonly params: readonly string[];
};

const escapes = new Map([
  [":", ";"],
  ["s", " "],
  ["\\", "\\"],
  ["r", "\r"],
  ["n", "\n"],
]);

/** IRCv3 tag-value unescaping: `\:` `\s` `\\` `\r` `\n`; another escaped character stands for itself; a lone trailing `\` drops. */
function unescapeTag(value: string): string {
  let out = "";
  for (let index = 0; index < value.length; index++) {
    const char = value.charAt(index);
    if (char !== "\\") {
      out += char;
      continue;
    }
    index++;
    if (index >= value.length) break;
    const next = value.charAt(index);
    out += escapes.get(next) ?? next;
  }
  return out;
}

/** Twitch IRC lines are at most a few KiB; anything far larger is not a chat line. */
const maxLine = 64 * 1024;

export const IrcMessage = {
  /** Parses one line (without its CRLF); null when it is not an IRC message. */
  parse(line: string): IrcMessage | null {
    if (line.length === 0 || line.length > maxLine) return null;
    let rest = line;
    const tags = new Map<string, string>();
    if (rest.startsWith("@")) {
      const end = rest.indexOf(" ");
      if (end < 0) return null;
      for (const tag of rest.slice(1, end).split(";")) {
        if (!tag) continue;
        const equals = tag.indexOf("=");
        if (equals < 0) tags.set(tag, "");
        else tags.set(tag.slice(0, equals), unescapeTag(tag.slice(equals + 1)));
      }
      rest = rest.slice(end + 1).trimStart();
    }
    let source: string | null = null;
    if (rest.startsWith(":")) {
      const end = rest.indexOf(" ");
      if (end < 0) return null;
      const prefix = rest.slice(1, end);
      source = prefix.split("!")[0] ?? prefix;
      rest = rest.slice(end + 1).trimStart();
    }
    const params: string[] = [];
    const trailing = rest.indexOf(" :");
    const head = trailing < 0 ? rest : rest.slice(0, trailing);
    const [command, ...middle] = head.split(" ").filter((part) => part.length > 0);
    if (!command) return null;
    params.push(...middle);
    if (trailing >= 0) params.push(rest.slice(trailing + 2));
    return { tags, source, command: command.toUpperCase(), params };
  },
  /** Splits a WebSocket frame (one or more CRLF-terminated lines) into lines. */
  lines(frame: string): string[] {
    return frame.split(/\r?\n/).filter((line) => line.length > 0);
  },
} as const;

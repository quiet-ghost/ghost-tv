import type { z } from "zod";
import {
  twitchAnnouncementColorSchema,
  twitchChatEventSchema,
  twitchChatReply,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type {
  TwitchChatEvent,
  TwitchChatIncoming,
  TwitchChatNoticeType,
  TwitchChatStyle,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { IrcMessage } from "./irc-message";

/**
 * What one IRC line means for chat: events in the EventSub reader's shapes, a line chat leaves out (`ignored`), or a
 * chat line that could not be read (`unreadable`), which the reader reports as a gap.
 */
export type IrcChatRead =
  | { readonly kind: "events"; readonly events: readonly TwitchChatEvent[] }
  | { readonly kind: "ignored" }
  | { readonly kind: "unreadable" };

/** What the mapper knows besides the line: the user IDs of logins seen in chat (for mentions) and channel names. */
export type IrcChatContext = {
  /** The user ID of a login seen in chat, for `@login` mentions. */
  readonly userOf: (login: string) => TwitchUserId | undefined;
  /** A channel's name for a shared-chat source; its ID when unknown. */
  readonly channelName: (channel: TwitchUserId) => string | undefined;
};

type Part = TwitchChatIncoming["parts"][number];
type Incoming = z.input<typeof twitchChatEventSchema>;
const ignored: IrcChatRead = { kind: "ignored" };
const unreadable: IrcChatRead = { kind: "unreadable" };

/** IRC `msg-id`s of USERNOTICE, as EventSub's notice types. */
const noticeTypes = new Map<string, TwitchChatNoticeType | "announcement">([
  ["sub", "sub"],
  ["resub", "resub"],
  ["subgift", "sub_gift"],
  ["submysterygift", "community_sub_gift"],
  ["giftpaidupgrade", "gift_paid_upgrade"],
  ["anongiftpaidupgrade", "gift_paid_upgrade"],
  ["primepaidupgrade", "prime_paid_upgrade"],
  ["standardpayforward", "pay_it_forward"],
  ["communitypayforward", "pay_it_forward"],
  ["raid", "raid"],
  ["unraid", "unraid"],
  ["bitsbadgetier", "bits_badge_tier"],
  ["charitydonation", "charity_donation"],
  ["modiversary", "modiversary"],
  ["announcement", "announcement"],
]);

/** PRIVMSG `msg-id`s that mark a message's style, as EventSub's `message_type`s map. */
const styles = new Map<string, TwitchChatStyle>([
  ["highlighted-message", "highlighted"],
  ["skip-subs-mode-message", "sub_only"],
  ["gigantified-emote-message", "gigantified"],
]);

const tag = (message: IrcMessage, name: string): string | undefined => {
  const value = message.tags.get(name);
  return value === undefined || value === "" ? undefined : value;
};

const userId = (value: string | undefined): TwitchUserId | undefined => {
  const parsed = twitchUserIdSchema.safeParse(value);
  return parsed.success ? parsed.data : undefined;
};

/** `subscriber/24,bits/100` as badges; `badge-info` gives subscribed months for `subscriber`/`founder`. */
function badges(message: IrcMessage) {
  const months = new Map<string, number>();
  for (const entry of (tag(message, "badge-info") ?? "").split(",")) {
    const [set, value] = entry.split("/");
    const count = Number(value);
    if (set && Number.isSafeInteger(count) && count > 0) months.set(set, count);
  }
  return (tag(message, "badges") ?? "").split(",").flatMap((entry) => {
    const slash = entry.indexOf("/");
    if (slash <= 0) return [];
    const setId = entry.slice(0, slash);
    const version = entry.slice(slash + 1);
    const count = setId === "subscriber" || setId === "founder" ? months.get(setId) : undefined;
    return [count ? { setId, version, months: count } : { setId, version }];
  });
}

type EmoteRange = { readonly id: string; readonly start: number; readonly end: number };

/** `25:0-4,12-16/1902:6-10`: emote IDs with inclusive code-point ranges, in message order, overlaps dropped. */
function emoteRanges(value: string | undefined, length: number): EmoteRange[] {
  const ranges = (value ?? "").split("/").flatMap((entry) => {
    const colon = entry.lastIndexOf(":");
    if (colon <= 0) return [];
    const id = entry.slice(0, colon);
    return entry
      .slice(colon + 1)
      .split(",")
      .flatMap((range) => {
        const [from, to] = range.split("-").map(Number);
        return from !== undefined &&
          to !== undefined &&
          Number.isSafeInteger(from) &&
          Number.isSafeInteger(to) &&
          from >= 0 &&
          from <= to &&
          to < length
          ? [{ id, start: from, end: to }]
          : [];
      });
  });
  const kept: EmoteRange[] = [];
  for (const range of ranges.toSorted((a, b) => a.start - b.start))
    if (range.start > (kept.at(-1)?.end ?? -1)) kept.push(range);
  return kept;
}

const mention = /@([A-Za-z0-9_]{1,25})\b/g;

/** Plain text, with `@login` of a user seen in chat as a mention (best effort: IRC names no mentioned user). */
function textParts(text: string, context: IrcChatContext): Part[] {
  const parts: Part[] = [];
  let last = 0;
  for (const match of text.matchAll(mention)) {
    const user = context.userOf((match[1] ?? "").toLowerCase());
    if (!user) continue;
    if (match.index > last) parts.push({ kind: "text", text: text.slice(last, match.index) });
    parts.push({ kind: "mention", userId: user, text: match[0] });
    last = match.index + match[0].length;
  }
  if (last < text.length) parts.push({ kind: "text", text: text.slice(last) });
  return parts;
}

/**
 * The message's fragments. IRC emote positions count Unicode code points (an emoji is one), so the text is walked by
 * code point, never by UTF-16 unit. A range whose text is not a plausible emote name stays text.
 */
export function ircMessageParts(
  text: string,
  emotes: string | undefined,
  context: IrcChatContext,
): Part[] {
  const points = Array.from(text);
  const parts: Part[] = [];
  let cursor = 0;
  for (const range of emoteRanges(emotes, points.length)) {
    const name = points.slice(range.start, range.end + 1).join("");
    if (!/^[a-zA-Z0-9_-]+$/.test(range.id) || name.length > 256 || /\s/.test(name)) continue;
    if (range.start > cursor)
      parts.push(...textParts(points.slice(cursor, range.start).join(""), context));
    parts.push({ kind: "emote", text: name, id: range.id, animated: false });
    cursor = range.end + 1;
  }
  if (cursor < points.length) parts.push(...textParts(points.slice(cursor).join(""), context));
  return parts;
}

/** `/me` arrives as `\x01ACTION text\x01`; emote positions count from after `ACTION `. */
function unwrapAction(text: string): string {
  return text.startsWith("\u0001ACTION ") && text.endsWith("\u0001")
    ? text.slice("\u0001ACTION ".length, -1)
    : text;
}

const color = (value: string | undefined) =>
  value && /^#[a-fA-F0-9]{6}$/.test(value) ? value : null;

/** The fields PRIVMSG and USERNOTICE share, or undefined when the sender or the room is missing. */
function sender(message: IrcMessage, channel: TwitchUserId, context: IrcChatContext) {
  const id = tag(message, "id");
  const user = userId(tag(message, "user-id"));
  const login = (tag(message, "login") ?? message.source ?? "").toLowerCase();
  const room = tag(message, "room-id");
  if (!id || !user || !login || (room !== undefined && room !== channel)) return undefined;
  const text = unwrapAction(message.params[1] ?? "");
  const origin = userId(tag(message, "source-room-id"));
  return {
    id,
    channelId: channel,
    userId: user,
    name: tag(message, "display-name") ?? login,
    login,
    text,
    color: color(tag(message, "color")),
    badges: badges(message),
    parts: ircMessageParts(text, tag(message, "emotes"), context),
    source:
      origin && origin !== channel
        ? { channelId: origin, name: context.channelName(origin) ?? origin }
        : null,
  };
}

function privmsg(message: IrcMessage, channel: TwitchUserId, context: IrcChatContext): IrcChatRead {
  const base = sender(message, channel, context);
  if (!base) return unreadable;
  const parent = tag(message, "reply-parent-msg-id");
  const incoming: Extract<Incoming, { kind: "message" }> = {
    kind: "message",
    message: {
      ...base,
      reply: parent
        ? twitchChatReply({
            messageId: parent,
            userId: userId(tag(message, "reply-parent-user-id")) ?? null,
            name:
              tag(message, "reply-parent-display-name") ??
              tag(message, "reply-parent-user-login") ??
              "Unknown user",
            login: tag(message, "reply-parent-user-login"),
            text: tag(message, "reply-parent-msg-body"),
          })
        : null,
    },
  };
  const style =
    styles.get(tag(message, "msg-id") ?? "") ??
    (tag(message, "animated-message-id") ? "effect" : undefined) ??
    (tag(message, "first-msg") === "1" ? "intro" : undefined);
  if (style) incoming.message.style = style;
  const bits = Number(tag(message, "bits"));
  if (Number.isSafeInteger(bits) && bits > 0) incoming.message.bits = bits;
  const reward = tag(message, "custom-reward-id");
  if (reward) incoming.message.rewardId = reward;
  return checked([incoming]);
}

function usernotice(
  message: IrcMessage,
  channel: TwitchUserId,
  context: IrcChatContext,
): IrcChatRead {
  const base = sender(message, channel, context);
  if (!base) return unreadable;
  const shared = tag(message, "msg-id") === "sharedchatnotice";
  const kind = (shared ? tag(message, "source-msg-id") : tag(message, "msg-id")) ?? "";
  const param = (name: string) =>
    shared
      ? (tag(message, `source-msg-param-${name}`) ?? tag(message, `msg-param-${name}`))
      : tag(message, `msg-param-${name}`);
  // A gift that is part of a community gift: the community gift's own row stands for all of them.
  if (kind === "subgift" && param("community-gift-id")) return ignored;
  const system = (tag(message, "system-msg") ?? "").slice(0, 1000);
  const type =
    kind === "viewermilestone"
      ? param("category") === "watch-streak"
        ? "watch_streak"
        : "other"
      : (noticeTypes.get(kind) ?? "other");
  return checked([
    {
      kind: "message",
      message: {
        ...base,
        reply: null,
        notice:
          type === "announcement"
            ? {
                type,
                color: twitchAnnouncementColorSchema
                  .catch("primary")
                  .parse(param("color")?.toLowerCase()),
                system,
              }
            : { type, system },
      },
    },
  ]);
}

function clearchat(message: IrcMessage, channel: TwitchUserId): IrcChatRead {
  const room = tag(message, "room-id");
  if (room !== undefined && room !== channel) return unreadable;
  const target = tag(message, "target-user-id");
  const login = message.params[1]?.toLowerCase();
  if (!target && !login) return checked([{ kind: "clear", channelId: channel }]);
  const user = userId(target);
  if (!user || !login) return unreadable;
  const who = { userId: user, login, name: login };
  const seconds = Number(tag(message, "ban-duration"));
  const timed = tag(message, "ban-duration") !== undefined;
  if (timed && !(Number.isSafeInteger(seconds) && seconds > 0)) return unreadable;
  return checked([
    { kind: "clear_user", channelId: channel, ...who },
    {
      kind: "moderated",
      channelId: channel,
      action: timed
        ? { kind: "timeout", ...who, seconds, moderator: "", reason: null }
        : { kind: "ban", ...who, moderator: "", reason: null },
    },
  ]);
}

function checked(events: readonly Incoming[]): IrcChatRead {
  const parsed: TwitchChatEvent[] = [];
  for (const event of events) {
    const result = twitchChatEventSchema.safeParse(event);
    if (!result.success) return unreadable;
    parsed.push(result.data);
  }
  return { kind: "events", events: parsed };
}

/**
 * Reads a chat line for `channel` (the channel joined as the line's `#login`). PRIVMSG and USERNOTICE become messages
 * (USERNOTICE with its notice and Twitch's `system-msg`); CLEARMSG a deletion; CLEARCHAT a clear, or a user's clear
 * with its timeout or ban (no moderator: IRC does not say who). Everything else is ignored here.
 */
export function ircChatEvents(
  message: IrcMessage,
  channel: TwitchUserId,
  context: IrcChatContext,
): IrcChatRead {
  switch (message.command) {
    case "PRIVMSG":
      return privmsg(message, channel, context);
    case "USERNOTICE":
      return usernotice(message, channel, context);
    case "CLEARMSG": {
      const room = tag(message, "room-id");
      const target = tag(message, "target-msg-id");
      if (!target || (room !== undefined && room !== channel)) return unreadable;
      return checked([{ kind: "delete", channelId: channel, messageId: target }]);
    }
    case "CLEARCHAT":
      return clearchat(message, channel);
    default:
      return ignored;
  }
}

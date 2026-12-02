import { z } from "zod";
import { RE2JS } from "re2js";
import { ChatSearch } from "./chat-search";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";

export const chatColorSchema = z.string().regex(/^#[a-fA-F0-9]{6}$/);
const login = z
  .string()
  .trim()
  .toLowerCase()
  .regex(/^[a-z0-9_]{1,25}$/);

/** Saved user regexes use a bounded, linear-time engine instead of native backtracking expressions. */
export const chatMatcherSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("user"), value: login }),
  // `contains` and `word` are separate variants so the client contract gets a tagged enum.
  z.strictObject({
    kind: z.literal("contains"),
    value: z.string().trim().min(1).max(250),
    caseSensitive: z.boolean().default(false),
  }),
  z.strictObject({
    kind: z.literal("word"),
    value: z.string().trim().min(1).max(250),
    caseSensitive: z.boolean().default(false),
  }),
  z.strictObject({
    kind: z.literal("regex"),
    value: z
      .string()
      .min(1)
      .max(250)
      .refine((value) => {
        try {
          return RE2JS.compile(value).programSize() <= 2000;
        } catch {
          return false;
        }
      }, "Use a valid RE2 expression with a compiled size of at most 2,000 instructions."),
    caseSensitive: z.boolean().default(false),
  }),
]);
export type ChatMatcher = z.infer<typeof chatMatcherSchema>;
export const chatHighlightRuleSchema = z.strictObject({
  id: z.string().min(1).max(64),
  matcher: chatMatcherSchema,
  color: chatColorSchema,
  sound: z.boolean().default(false),
  enabled: z.boolean().default(true),
});
export const chatIgnoreRuleSchema = z.strictObject({
  id: z.string().min(1).max(64),
  matcher: chatMatcherSchema,
  action: z.enum(["hide", "dim"]),
  enabled: z.boolean().default(true),
});
const themeSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.enum(["dark", "light", "rose-pine"]) }),
  z.strictObject({
    kind: z.literal("custom"),
    background: chatColorSchema,
    foreground: chatColorSchema,
    muted: chatColorSchema,
    accent: chatColorSchema,
    border: chatColorSchema,
    alternate: chatColorSchema,
    highlight: chatColorSchema,
  }),
]);
export type ChatTheme = z.infer<typeof themeSchema>;
const appearanceSchema = z.strictObject({
  theme: themeSchema.default({ kind: "dark" }),
  fontFamily: z
    .string()
    .trim()
    .min(1)
    .max(100)
    .regex(/^[\p{L}\p{N} _,'-]+$/u)
    .default("Segoe UI"),
  fontSize: z.number().int().min(10).max(24).default(13),
  lineHeight: z.number().min(1.1).max(2).default(1.35),
  compact: z.boolean().default(true),
  timestamps: z.boolean().default(true),
  timestampSeconds: z.boolean().default(false),
  /** How timestamps read: `24h` (14:05) or `12h` (2:05). */
  clock: z.enum(["24h", "12h"]).default("24h"),
  boldNames: z.boolean().default(true),
  badges: z.boolean().default(true),
  alternatingRows: z.boolean().default(false),
  separators: z.boolean().default(false),
  showDeleted: z.boolean().default(true),
  animatedEmotes: z.boolean().default(true),
  /** New messages fade in as they arrive; off, they appear at once. */
  fadeIn: z.boolean().default(true),
  /** Channels show as tabs across the header; off, only the channel dropdown shows, for a cleaner header. */
  channelTabs: z.boolean().default(true),
  emoteScale: z.number().min(0.75).max(2).default(1),
});
const shortcutSchema = z
  .string()
  .max(60)
  .refine(
    (value) =>
      value === "" ||
      /^(?=.+\+)(?:Ctrl\+)?(?:Alt\+)?(?:Shift\+)?(?:Meta\+)?(?:[A-Z0-9]|ArrowLeft|ArrowRight|ArrowUp|ArrowDown|Enter|Escape)$/.test(
        value,
      ),
    "Use a modifier plus key, such as Ctrl+F or Alt+M.",
  );
export const chatShortcutsSchema = z.strictObject({
  search: shortcutSchema.default("Ctrl+F"),
  mentions: shortcutSchema.default("Alt+M"),
  newTab: shortcutSchema.default("Ctrl+Alt+T"),
  splitRight: shortcutSchema.default("Ctrl+Alt+H"),
  splitDown: shortcutSchema.default("Ctrl+Alt+V"),
  nextPane: shortcutSchema.default("Ctrl+Alt+ArrowRight"),
  previousPane: shortcutSchema.default("Ctrl+Alt+ArrowLeft"),
  settings: shortcutSchema.default("Ctrl+Alt+S"),
});
/** How long saved messages are kept: 1, 7, 30 or 90 days, or `forever` (until the size limit trims the oldest). */
export const chatLogRetentionSchema = z.union([
  z.literal(1),
  z.literal(7),
  z.literal(30),
  z.literal(90),
  z.literal("forever"),
]);
export type ChatLogRetention = z.infer<typeof chatLogRetentionSchema>;
/**
 * The most saved logs may take on disk (`ChatLogSize`): a fixed size, or `disk`, which keeps 2 GB of the data volume
 * free. Policies saved before this setting existed read as `1gb`.
 */
export const chatLogLimitSchema = z.enum(["256mb", "1gb", "5gb", "20gb", "disk"]);
export type ChatLogLimit = z.infer<typeof chatLogLimitSchema>;
/** Channels named in a logging channel list; the chat reader's sanity bound (`chatWorkspaceLimits.channels`). */
const loggingChannelIds = z
  .array(twitchUserIdSchema)
  .max(500)
  .refine((ids) => new Set(ids).size === ids.length, "Name each channel once.");
/**
 * Which channels are saved: every channel chat reads except `except`, or only the `chosen` ones. The per-channel toggle
 * edits whichever list the mode keeps.
 */
export const chatLogChannelsSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("all"), except: loggingChannelIds.default([]) }),
  z.strictObject({ kind: z.literal("chosen"), channelIds: loggingChannelIds }),
]);
export type ChatLogChannels = z.infer<typeof chatLogChannelsSchema>;
const loggingFields = {
  limit: chatLogLimitSchema.default("1gb"),
  channels: chatLogChannelsSchema.default({ kind: "all", except: [] }),
};
export const chatLoggingSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("off"),
    retentionDays: chatLogRetentionSchema.default(7),
    ...loggingFields,
  }),
  z.strictObject({
    kind: z.literal("on"),
    retentionDays: chatLogRetentionSchema,
    ...loggingFields,
  }),
]);
export type ChatLogging = z.infer<typeof chatLoggingSchema>;

/** What a logging policy decides: whether a channel's messages are saved, and the age cut-off at a time. */
export const ChatLogging = {
  records(policy: ChatLogging, channel: TwitchUserId): boolean {
    if (policy.kind !== "on") return false;
    return policy.channels.kind === "all"
      ? !policy.channels.except.includes(channel)
      : policy.channels.channelIds.includes(channel);
  },
  /** The oldest receive time kept at `at`; null when kept forever. */
  cutoff(policy: ChatLogging, at: string): string | null {
    const days = policy.retentionDays;
    return days === "forever" ? null : new Date(Date.parse(at) - days * 86_400_000).toISOString();
  },
} as const;

/** Account preferences are complete after parsing; optional stored settings receive intentional UI defaults. */
export const chatPreferencesSchema = z
  .strictObject({
    version: z.literal(1).default(1),
    appearance: appearanceSchema.prefault({}),
    pauseOnHover: z.boolean().default(false),
    highlightMentions: z.boolean().default(true),
    highlightReplies: z.boolean().default(true),
    /** Marks a first-time chatter's intro message (Twitch's `user_intro`). */
    highlightFirstMessages: z.boolean().default(true),
    highlightOwnMessages: z.boolean().default(false),
    highlights: z.array(chatHighlightRuleSchema).max(40).default([]),
    ignores: z.array(chatIgnoreRuleSchema).max(40).default([]),
    filters: z
      .array(
        z.strictObject({
          id: z.uuid(),
          name: z.string().trim().min(1).max(40),
          query: z
            .string()
            .trim()
            .min(1)
            .max(500)
            .refine(
              (value) => ChatSearch.compile(value).ok,
              "Use valid chat search syntax, including valid RE2 expressions.",
            ),
        }),
      )
      .max(20)
      .default([]),
    notifications: z
      .strictObject({
        sound: z.boolean().default(false),
        desktop: z.boolean().default(false),
        volume: z.number().min(0).max(1).default(0.3),
      })
      .prefault({}),
    logging: chatLoggingSchema.default({
      kind: "off",
      retentionDays: 7,
      limit: "1gb",
      channels: { kind: "all", except: [] },
    }),
    /**
     * When a channel opens without enough saved history, its recent chat is read from recent-messages.robotty.de,
     * which learns the names of the channels opened.
     */
    recentMessages: z.boolean().default(true),
    favorites: z.array(z.string().min(1).max(200)).max(200).default([]),
    commands: z
      .array(
        z.strictObject({
          name: z
            .string()
            .trim()
            .toLowerCase()
            .regex(/^![a-z0-9_]{1,30}$/),
          response: z.string().trim().min(1).max(500),
        }),
      )
      .max(30)
      .default([]),
    shortcuts: chatShortcutsSchema.prefault({}),
  })
  .superRefine((preferences, context) => {
    for (const key of ["highlights", "ignores", "filters"] as const) {
      const ids = preferences[key].map((rule) => rule.id);
      if (new Set(ids).size !== ids.length)
        context.addIssue({
          code: "custom",
          path: [key],
          message: "Each chat rule needs a unique ID.",
        });
    }
    if (
      new Set(preferences.commands.map((command) => command.name)).size !==
      preferences.commands.length
    )
      context.addIssue({
        code: "custom",
        path: ["commands"],
        message: "Custom command names must be unique.",
      });
    const shortcuts = Object.values(preferences.shortcuts).filter(Boolean);
    if (new Set(shortcuts).size !== shortcuts.length)
      context.addIssue({
        code: "custom",
        path: ["shortcuts"],
        message: "Each shortcut must be unique.",
      });
  });
export type ChatPreferences = z.infer<typeof chatPreferencesSchema>;
export const chatPreferencesRecordSchema = z.object({
  revision: z.number().int().nonnegative(),
  preferences: chatPreferencesSchema,
});
export type ChatPreferencesRecord = z.infer<typeof chatPreferencesRecordSchema>;
export const chatPreferencesInputSchema = z.strictObject({
  expectedRevision: z.number().int().nonnegative(),
  preferences: chatPreferencesSchema,
});

/** Theme colors are scoped to chat; dashboard and financial-report tokens remain independent. */
export const ChatPreferences = {
  defaults(): ChatPreferences {
    return chatPreferencesSchema.parse({});
  },
  palette(theme: ChatTheme) {
    if (theme.kind === "custom") return theme;
    if (theme.kind === "light")
      return {
        background: "#fafafa",
        foreground: "#252525",
        muted: "#666666",
        accent: "#6441a5",
        border: "#dddddd",
        alternate: "#eeeeee",
        highlight: "#fff0b3",
      };
    if (theme.kind === "rose-pine")
      return {
        background: "#191724",
        foreground: "#e0def4",
        muted: "#908caa",
        accent: "#ebbcba",
        border: "#403d52",
        alternate: "#1f1d2e",
        highlight: "#403047",
      };
    return {
      background: "#181818",
      foreground: "#dadada",
      muted: "#999999",
      accent: "#b59cfa",
      border: "#363636",
      alternate: "#202020",
      highlight: "#40334b",
    };
  },
} as const;

import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { LedgerResult } from "../../ledger-result";

const messageId = z.string().min(1).max(128);
const reason = z.string().trim().max(500);
const duration = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("stream") }),
  z.strictObject({ kind: z.literal("seconds"), seconds: z.number().int().min(30).max(1800) }),
]);
/** Commands never accept acting-user IDs, tokens, URLs, or arbitrary Helix fields. */
export const twitchModerationCommandSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("delete"), messageId }),
  z.strictObject({ kind: z.literal("clear") }),
  z.strictObject({ kind: z.literal("ban"), userId: twitchUserIdSchema, reason }),
  z.strictObject({
    kind: z.literal("timeout"),
    userId: twitchUserIdSchema,
    seconds: z.number().int().min(1).max(1209600),
    reason,
  }),
  z.strictObject({ kind: z.literal("unban"), userId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("warn"), userId: twitchUserIdSchema, reason: reason.min(1) }),
  z.strictObject({
    kind: z.literal("announcement"),
    message: z.string().trim().min(1).max(500),
    color: z.enum(["primary", "blue", "green", "orange", "purple"]),
  }),
  z.strictObject({ kind: z.literal("pin"), messageId, duration }),
  z.strictObject({ kind: z.literal("update_pin"), messageId, duration }),
  z.strictObject({ kind: z.literal("unpin"), messageId }),
  z.strictObject({
    kind: z.literal("slow"),
    setting: z.discriminatedUnion("kind", [
      z.strictObject({ kind: z.literal("off") }),
      z.strictObject({ kind: z.literal("on"), seconds: z.number().int().min(3).max(120) }),
    ]),
  }),
  z.strictObject({
    kind: z.literal("followers"),
    setting: z.discriminatedUnion("kind", [
      z.strictObject({ kind: z.literal("off") }),
      z.strictObject({ kind: z.literal("on"), minutes: z.number().int().min(0).max(129600) }),
    ]),
  }),
  z.strictObject({
    kind: z.literal("delay"),
    setting: z.discriminatedUnion("kind", [
      z.strictObject({ kind: z.literal("off") }),
      z.strictObject({
        kind: z.literal("on"),
        seconds: z.union([z.literal(2), z.literal(4), z.literal(6)]),
      }),
    ]),
  }),
  z.strictObject({ kind: z.literal("subscribers"), enabled: z.boolean() }),
  z.strictObject({ kind: z.literal("emotes_only"), enabled: z.boolean() }),
  z.strictObject({ kind: z.literal("unique"), enabled: z.boolean() }),
  z.strictObject({ kind: z.literal("automod"), messageId, decision: z.enum(["ALLOW", "DENY"]) }),
  z.strictObject({ kind: z.literal("shield"), enabled: z.boolean() }),
  z.strictObject({
    kind: z.literal("unban_request"),
    requestId: messageId,
    decision: z.enum(["approved", "denied"]),
    reason,
  }),
  z.strictObject({
    kind: z.literal("suspicious"),
    userId: twitchUserIdSchema,
    status: z.enum(["ACTIVE_MONITORING", "RESTRICTED", "NO_TREATMENT"]),
  }),
  z.strictObject({ kind: z.literal("add_moderator"), userId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("remove_moderator"), userId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("add_vip"), userId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("remove_vip"), userId: twitchUserIdSchema }),
  /** `userId` is the raided channel. */
  z.strictObject({ kind: z.literal("raid"), userId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("cancel_raid") }),
  /** `userId` is the channel receiving the Shoutout. */
  z.strictObject({ kind: z.literal("shoutout"), userId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("marker"), description: z.string().trim().max(140) }),
]);
export type TwitchModerationCommand = z.infer<typeof twitchModerationCommandSchema>;
export const twitchModerationActionSchema = z.enum([
  "delete",
  "clear",
  "ban",
  "timeout",
  "unban",
  "warn",
  "announcement",
  "pin",
  "update_pin",
  "unpin",
  "slow",
  "followers",
  "delay",
  "subscribers",
  "emotes_only",
  "unique",
  "automod",
  "shield",
  "unban_request",
  "suspicious",
  "add_moderator",
  "remove_moderator",
  "add_vip",
  "remove_vip",
  "raid",
  "cancel_raid",
  "shoutout",
  "marker",
]);
export const twitchPrivateFeatureSchema = z.enum(["automod", "suspicious", "activity"]);
export type TwitchPrivateFeature = z.infer<typeof twitchPrivateFeatureSchema>;
const actionScopes = {
  delete: "moderator:manage:chat_messages",
  clear: "moderator:manage:chat_messages",
  pin: "moderator:manage:chat_messages",
  update_pin: "moderator:manage:chat_messages",
  unpin: "moderator:manage:chat_messages",
  ban: "moderator:manage:banned_users",
  timeout: "moderator:manage:banned_users",
  unban: "moderator:manage:banned_users",
  warn: "moderator:manage:warnings",
  announcement: "moderator:manage:announcements",
  slow: "moderator:manage:chat_settings",
  followers: "moderator:manage:chat_settings",
  delay: "moderator:manage:chat_settings",
  subscribers: "moderator:manage:chat_settings",
  emotes_only: "moderator:manage:chat_settings",
  unique: "moderator:manage:chat_settings",
  automod: "moderator:manage:automod",
  shield: "moderator:manage:shield_mode",
  unban_request: "moderator:manage:unban_requests",
  suspicious: "moderator:manage:suspicious_users",
  add_moderator: "channel:manage:moderators",
  remove_moderator: "channel:manage:moderators",
  add_vip: "channel:manage:vips",
  remove_vip: "channel:manage:vips",
  raid: "channel:manage:raids",
  cancel_raid: "channel:manage:raids",
  shoutout: "moderator:manage:shoutouts",
  marker: "channel:manage:broadcast",
} satisfies Record<TwitchModerationCommand["kind"], string>;
/** Helix accepts these only with the broadcaster's own token; a moderator's role never unlocks them. */
const broadcasterOnly: ReadonlySet<TwitchModerationCommand["kind"]> = new Set([
  "add_moderator",
  "remove_moderator",
  "add_vip",
  "remove_vip",
  "raid",
  "cancel_raid",
  "marker",
]);
const activityScopes = [
  ["moderator:read:blocked_terms", "moderator:manage:blocked_terms"],
  ["moderator:read:chat_settings", "moderator:manage:chat_settings"],
  ["moderator:read:unban_requests", "moderator:manage:unban_requests"],
  ["moderator:read:banned_users", "moderator:manage:banned_users"],
  ["moderator:read:chat_messages", "moderator:manage:chat_messages"],
  ["moderator:read:warnings", "moderator:manage:warnings"],
  ["moderator:read:moderators"],
  ["moderator:read:vips"],
] as const;
/** Scopes describe endpoint consent; channel role is independently verified with the acting token. */
export const TwitchModeration = {
  scope: (kind: TwitchModerationCommand["kind"]) => actionScopes[kind],
  broadcasterOnly: (kind: TwitchModerationCommand["kind"]) => broadcasterOnly.has(kind),
  /** The actions this role may take with these scopes. */
  actions(
    scopes: readonly string[],
    role: "broadcaster" | "moderator",
  ): TwitchModerationCommand["kind"][] {
    return twitchModerationActionSchema.options.filter(
      (kind) =>
        scopes.includes(actionScopes[kind]) &&
        (role === "broadcaster" || !broadcasterOnly.has(kind)),
    );
  },
  features(scopes: readonly string[]): TwitchPrivateFeature[] {
    const features: TwitchPrivateFeature[] = [];
    if (scopes.includes("moderator:manage:automod")) features.push("automod");
    if (scopes.includes("moderator:read:suspicious_users")) features.push("suspicious");
    if (activityScopes.every((group) => group.some((scope) => scopes.includes(scope))))
      features.push("activity");
    return features;
  },
  readable(scopes: readonly string[]): ("pins" | "shield" | "unban_requests")[] {
    const allowed: ("pins" | "shield" | "unban_requests")[] = [];
    if (
      scopes.includes("moderator:read:chat_messages") ||
      scopes.includes("moderator:manage:chat_messages")
    )
      allowed.push("pins");
    if (
      scopes.includes("moderator:read:shield_mode") ||
      scopes.includes("moderator:manage:shield_mode")
    )
      allowed.push("shield");
    if (
      scopes.includes("moderator:read:unban_requests") ||
      scopes.includes("moderator:manage:unban_requests")
    )
      allowed.push("unban_requests");
    return allowed;
  },
  requestedScopes: [
    ...new Set([
      "user:read:chat",
      "user:write:chat",
      "channel:moderate",
      "user:read:emotes",
      "user:read:moderated_channels",
      "moderator:read:chat_settings",
      "moderator:read:suspicious_users",
      "moderator:read:blocked_terms",
      "moderator:read:moderators",
      "moderator:read:vips",
      ...Object.values(actionScopes),
    ]),
  ],
} as const;
export const twitchChatSettingsSchema = z.object({
  slow_mode: z.boolean(),
  slow_mode_wait_time: z.number().nullable(),
  follower_mode: z.boolean(),
  follower_mode_duration: z.number().nullable(),
  subscriber_mode: z.boolean(),
  emote_mode: z.boolean(),
  unique_chat_mode: z.boolean(),
  non_moderator_chat_delay: z.boolean().optional(),
  non_moderator_chat_delay_duration: z.number().nullable().optional(),
});
export const twitchPinnedMessageSchema = z.object({
  id: messageId,
  name: z.string().max(100),
  text: z.string().max(4096),
  endsAt: z.iso.datetime({ offset: true }).nullable(),
});
export const twitchUnbanRequestSchema = z.object({
  id: messageId,
  userId: twitchUserIdSchema,
  name: z.string().max(100),
  text: z.string().max(4096),
  createdAt: z.string(),
});
export const twitchUnbanPageSchema = z.object({
  requests: z.array(twitchUnbanRequestSchema).max(20),
  cursor: z.string().max(2048).nullable(),
});
export type TwitchUnbanPage = z.infer<typeof twitchUnbanPageSchema>;
export const twitchHeldMessageSchema = z.object({
  id: messageId,
  userId: twitchUserIdSchema,
  name: z.string().max(100),
  text: z.string().max(4096),
  reason: z.string().max(100),
  /** AutoMod's category (`aggressive`, `swearing`…) for a message it caught; `null` for a blocked term. */
  category: z.string().max(100).nullable(),
  heldAt: z.string(),
});
export const twitchSuspiciousMessageSchema = z.object({
  id: messageId,
  userId: twitchUserIdSchema,
  name: z.string().max(100),
  text: z.string().max(4096),
  status: z.string().max(100),
});
export const twitchActivitySchema = z.object({
  id: messageId,
  action: z.string().max(100),
  moderator: z.string().max(100),
  target: z.string().max(100).nullable(),
  at: z.string(),
});
export const twitchPrivateEventSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("hold"),
    channelId: twitchUserIdSchema,
    message: twitchHeldMessageSchema,
  }),
  z.object({ kind: z.literal("resolve"), channelId: twitchUserIdSchema, messageId }),
  z.object({
    kind: z.literal("suspicious"),
    channelId: twitchUserIdSchema,
    message: twitchSuspiciousMessageSchema,
  }),
  z.object({
    kind: z.literal("treatment"),
    channelId: twitchUserIdSchema,
    userId: twitchUserIdSchema,
    status: z.string().max(100),
  }),
  z.object({
    kind: z.literal("activity"),
    channelId: twitchUserIdSchema,
    event: twitchActivitySchema,
  }),
]);
export type TwitchPrivateEvent = z.infer<typeof twitchPrivateEventSchema>;
export const twitchPrivateSnapshotSchema = z.object({
  streams: z
    .array(
      z.object({
        feature: twitchPrivateFeatureSchema,
        state: z.enum(["connecting", "live", "gap", "unavailable"]),
        gaps: z.number().int().nonnegative(),
      }),
    )
    .max(3),
  held: z.array(twitchHeldMessageSchema).max(100),
  suspicious: z.array(twitchSuspiciousMessageSchema).max(100),
  activity: z.array(twitchActivitySchema).max(100),
});
export type TwitchPrivateSnapshot = z.infer<typeof twitchPrivateSnapshotSchema>;
const resource = <T extends z.ZodType>(schema: T) =>
  z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("ready"), value: schema }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]);
export const twitchModerationSnapshotSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("viewer"),
    actorId: twitchUserIdSchema,
    channelId: twitchUserIdSchema,
  }),
  z.object({
    kind: z.literal("moderator"),
    actorId: twitchUserIdSchema,
    channelId: twitchUserIdSchema,
    role: z.enum(["broadcaster", "moderator"]),
    actions: z.array(twitchModerationActionSchema),
    readable: z.array(z.enum(["pins", "shield", "unban_requests"])),
    missingScopes: z.array(z.string()),
    settings: resource(twitchChatSettingsSchema),
    pinned: resource(twitchPinnedMessageSchema.nullable()),
    shield: resource(z.boolean()),
    feed: twitchPrivateSnapshotSchema,
  }),
]);
export type TwitchModerationSnapshot = z.infer<typeof twitchModerationSnapshotSchema>;
/** Helix reads and writes are always performed with this account's own token, including role discovery. */
export type TwitchModerationSource = {
  role(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<"broadcaster" | "moderator" | "viewer">>;
  /** Whether `userId` moderates the broadcaster's own channel, read with the broadcaster's token. */
  moderatorOf(
    broadcaster: TwitchAuthorizedAccount,
    userId: TwitchUserId,
  ): Promise<LedgerResult<boolean>>;
  settings(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<z.infer<typeof twitchChatSettingsSchema>>>;
  pinned(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<z.infer<typeof twitchPinnedMessageSchema> | null>>;
  shield(account: TwitchAuthorizedAccount, channel: TwitchUserId): Promise<LedgerResult<boolean>>;
  unbanRequests(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    cursor: string | null,
  ): Promise<LedgerResult<z.infer<typeof twitchUnbanPageSchema>>>;
  act(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    command: TwitchModerationCommand,
  ): Promise<LedgerResult<void>>;
};
/** One private reader per actor multiplexes only scope/role-verified channel features. */
export type TwitchModerationEventSource = {
  connect(input: {
    readonly userId: TwitchUserId;
    readonly channels: readonly {
      readonly channelId: TwitchUserId;
      readonly features: readonly TwitchPrivateFeature[];
    }[];
    readonly account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>;
    readonly onEvent: (event: TwitchPrivateEvent) => void;
    readonly onState: (
      channel: TwitchUserId,
      feature: TwitchPrivateFeature,
      state: "connecting" | "live" | "gap" | "unavailable",
    ) => void;
  }): { close(): void };
};

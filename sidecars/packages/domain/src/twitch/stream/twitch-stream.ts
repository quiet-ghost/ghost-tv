import { z } from "zod";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { LedgerCache } from "../../ledger-cache";
import {
  createTwitchStreamActivityLog,
  twitchStreamActivityLimit,
  twitchStreamActivitySchema,
} from "./twitch-stream-activity";
import type { TwitchStreamActivityLog } from "./twitch-stream-activity";
import { twitchStreamGoalLimit, twitchStreamGoalSchema } from "./twitch-stream-goals";
import type { TwitchStreamGoal } from "./twitch-stream-goals";
import { createTwitchStreamSessionLog, twitchStreamSessionSchema } from "./twitch-stream-session";
import type { TwitchStreamSessionLog } from "./twitch-stream-session";
import { twitchRewardQueueSchema } from "./twitch-stream-rewards";
import type { OwnerRewards, TwitchRewardQueue } from "./twitch-stream-rewards";

/** Content classification labels a broadcaster sets; Twitch derives "MatureGame" from the category itself. */
export const twitchStreamLabelSchema = z.enum([
  "DebatedSocialIssuesAndPolitics",
  "DrugsIntoxication",
  "SexualThemes",
  "ViolentGraphic",
  "Gambling",
  "ProfanityVulgarity",
]);
export type TwitchStreamLabel = z.infer<typeof twitchStreamLabelSchema>;

const categoryId = z.string().regex(/^[0-9]{1,20}$/);
const helixId = z.string().min(1).max(128);
const login = z.string().regex(/^[a-zA-Z0-9_]{1,25}$/);
const count = z.number().int().nonnegative();
const moment = z.iso.datetime({ offset: true });

export const twitchStreamCategorySchema = z.object({
  id: categoryId,
  name: z.string().min(1).max(200),
});
export type TwitchStreamCategory = z.infer<typeof twitchStreamCategorySchema>;
export const twitchStreamCategoriesSchema = z.object({
  categories: z.array(twitchStreamCategorySchema).max(20),
});

/** Editable channel information (Get/Modify Channel Information). */
export const twitchStreamInfoSchema = z.object({
  title: z.string().max(1000),
  category: twitchStreamCategorySchema.nullable(),
  tags: z.array(z.string().max(25)).max(10),
  language: z.string().max(30),
  labels: z.array(twitchStreamLabelSchema).max(6),
  brandedContent: z.boolean(),
});
export type TwitchStreamInfo = z.infer<typeof twitchStreamInfoSchema>;

export const twitchStreamBroadcastSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("offline") }),
  z.object({
    kind: z.literal("live"),
    viewers: count,
    startedAt: moment,
    /** At `fetchedAt`. */
    uptimeSeconds: count,
    thumbnailUrl: z.url(),
    /** The same preview at 640 × 360, for the preview panel. */
    previewUrl: z.url(),
  }),
]);
export type TwitchStreamBroadcast = z.infer<typeof twitchStreamBroadcastSchema>;

export const twitchStreamPollSchema = z.object({
  id: helixId,
  title: z.string().max(200),
  status: z.enum(["ACTIVE", "COMPLETED", "TERMINATED", "ARCHIVED", "MODERATED", "INVALID"]),
  choices: z.array(z.object({ id: helixId, title: z.string().max(100), votes: count })).max(5),
  durationSeconds: count,
  startedAt: moment,
  endedAt: moment.nullable(),
});
export type TwitchStreamPoll = z.infer<typeof twitchStreamPollSchema>;

export const twitchStreamPredictionSchema = z.object({
  id: helixId,
  title: z.string().max(200),
  status: z.enum(["ACTIVE", "LOCKED", "RESOLVED", "CANCELED"]),
  winningOutcomeId: helixId.nullable(),
  outcomes: z
    .array(
      z.object({
        id: helixId,
        title: z.string().max(100),
        color: z.enum(["BLUE", "PINK"]),
        users: count,
        points: count,
      }),
    )
    .max(10),
  windowSeconds: count,
  createdAt: moment,
  lockedAt: moment.nullable(),
  endedAt: moment.nullable(),
});
export type TwitchStreamPrediction = z.infer<typeof twitchStreamPredictionSchema>;

export const twitchStreamAdScheduleSchema = z.object({
  nextAdAt: moment.nullable(),
  lastAdAt: moment.nullable(),
  durationSeconds: count,
  prerollFreeSeconds: count,
  snoozeCount: count,
  snoozeRefreshAt: moment.nullable(),
});
export type TwitchStreamAdSchedule = z.infer<typeof twitchStreamAdScheduleSchema>;

export const twitchStreamSubscribersSchema = z.object({ total: count, points: count });
export type TwitchStreamSubscribers = z.infer<typeof twitchStreamSubscribersSchema>;

/** One part of the stream manager: read, or why not (a missing permission, a non-affiliate channel, an outage). */
const part = <T extends z.ZodType>(schema: T) =>
  z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("ready"), value: schema }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]);
type Part<T> = { kind: "ready"; value: T } | { kind: "unavailable"; message: string };

export const twitchStreamSnapshotSchema = z.object({
  channelId: twitchUserIdSchema,
  login,
  name: z.string().min(1).max(100),
  info: twitchStreamInfoSchema,
  broadcast: part(twitchStreamBroadcastSchema),
  followers: part(count),
  subscribers: part(twitchStreamSubscribersSchema),
  /** The latest poll (active or ended), or none yet. */
  poll: part(twitchStreamPollSchema.nullable()),
  prediction: part(twitchStreamPredictionSchema.nullable()),
  ads: part(twitchStreamAdScheduleSchema),
  /** Stream-manager permissions the saved grant lacks; their controls stay off until the owner signs in again. */
  missingScopes: z.array(z.string()).max(50),
  /** The latest follows, subs, cheers, raids and redemptions EventSub reported since the service started, newest first. */
  activity: z.array(twitchStreamActivitySchema).max(twitchStreamActivityLimit),
  /** Active creator goals, oldest first. */
  goals: part(z.array(twitchStreamGoalSchema).max(twitchStreamGoalLimit)),
  /** The current or last broadcast as the service counted it; `null` before it has seen one. */
  session: twitchStreamSessionSchema.nullable(),
  /** The image Twitch shows on the channel while offline, on Twitch's image CDN, or none. */
  offlineImageUrl: z.url().nullable(),
  /** Pending channel point redemptions of rewards ghost-stream manages, kept current by EventSub. */
  rewards: twitchRewardQueueSchema,
  fetchedAt: z.iso.datetime(),
});
export type TwitchStreamSnapshot = z.infer<typeof twitchStreamSnapshotSchema>;

const tag = z
  .string()
  .trim()
  .regex(/^[\p{L}\p{N}]{1,25}$/u);
const choice = z.string().trim().min(1).max(25);
/** Commands carry no broadcaster IDs or tokens: every one acts on the owner's own channel with their own grant. */
export const twitchStreamCommandSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("update"),
    title: z.string().trim().min(1).max(140),
    /** `null` clears the category. */
    categoryId: categoryId.nullable(),
    tags: z.array(tag).max(10),
    language: z.string().regex(/^([a-z]{2}(-[a-z]{2})?|other)$/),
    labels: z.array(twitchStreamLabelSchema).max(6),
    brandedContent: z.boolean(),
  }),
  z.strictObject({
    kind: z.literal("poll"),
    title: z.string().trim().min(1).max(60),
    choices: z.array(choice).min(2).max(5),
    durationSeconds: z.number().int().min(15).max(1800),
  }),
  z.strictObject({ kind: z.literal("end_poll"), pollId: helixId, show: z.boolean() }),
  z.strictObject({
    kind: z.literal("prediction"),
    title: z.string().trim().min(1).max(45),
    outcomes: z.array(choice).min(2).max(10),
    windowSeconds: z.number().int().min(30).max(1800),
  }),
  z.strictObject({ kind: z.literal("lock_prediction"), predictionId: helixId }),
  z.strictObject({
    kind: z.literal("resolve_prediction"),
    predictionId: helixId,
    outcomeId: helixId,
  }),
  z.strictObject({ kind: z.literal("cancel_prediction"), predictionId: helixId }),
  z.strictObject({
    kind: z.literal("commercial"),
    lengthSeconds: z.number().int().min(30).max(180),
  }),
  z.strictObject({ kind: z.literal("snooze_ad") }),
  z.strictObject({ kind: z.literal("raid"), login }),
  z.strictObject({ kind: z.literal("cancel_raid") }),
  z.strictObject({ kind: z.literal("shoutout"), login }),
  z.strictObject({ kind: z.literal("marker"), description: z.string().trim().max(140) }),
  z.strictObject({ kind: z.literal("clip") }),
]);
export type TwitchStreamCommand = z.infer<typeof twitchStreamCommandSchema>;

/** What Twitch confirmed, in words, with a link where there is one (a new clip's editor). */
export const twitchStreamReceiptSchema = z.object({
  message: z.string(),
  url: z.url().nullable(),
});
export type TwitchStreamReceipt = z.infer<typeof twitchStreamReceiptSchema>;

/** The Helix reads behind the stream manager, each on its own so one missing permission hides only its part. */
export type TwitchStreamChannel = {
  readonly login: string;
  readonly name: string;
  readonly info: TwitchStreamInfo;
  readonly offlineImageUrl: string | null;
};
export type TwitchStreamLive =
  | { readonly kind: "offline" }
  | {
      readonly kind: "live";
      readonly viewers: number;
      readonly startedAt: string;
      readonly thumbnailUrl: string;
      readonly previewUrl: string;
    };

/** Every call acts on the account's own channel with its own token. Writes are never retried. */
export type TwitchStreamSource = {
  channel(account: TwitchAuthorizedAccount): Promise<LedgerResult<TwitchStreamChannel>>;
  live(account: TwitchAuthorizedAccount): Promise<LedgerResult<TwitchStreamLive>>;
  followers(account: TwitchAuthorizedAccount): Promise<LedgerResult<number>>;
  subscribers(account: TwitchAuthorizedAccount): Promise<LedgerResult<TwitchStreamSubscribers>>;
  poll(account: TwitchAuthorizedAccount): Promise<LedgerResult<TwitchStreamPoll | null>>;
  prediction(
    account: TwitchAuthorizedAccount,
  ): Promise<LedgerResult<TwitchStreamPrediction | null>>;
  ads(account: TwitchAuthorizedAccount): Promise<LedgerResult<TwitchStreamAdSchedule>>;
  goals(account: TwitchAuthorizedAccount): Promise<LedgerResult<TwitchStreamGoal[]>>;
  categories(
    account: TwitchAuthorizedAccount,
    query: string,
  ): Promise<LedgerResult<TwitchStreamCategory[]>>;
  act(
    account: TwitchAuthorizedAccount,
    command: TwitchStreamCommand,
  ): Promise<LedgerResult<TwitchStreamReceipt>>;
};

/** What each stream-manager permission unlocks, in the words the owner sees. */
const scopeFeatures = {
  "channel:manage:broadcast": "stream info editing and markers",
  "channel:manage:polls": "polls",
  "channel:manage:predictions": "predictions",
  "channel:edit:commercial": "running ads",
  "channel:read:ads": "the ad schedule",
  "channel:manage:ads": "snoozing ads",
  "channel:manage:raids": "raids",
  "moderator:manage:shoutouts": "shoutouts",
  "clips:edit": "clips",
  "channel:read:subscriptions": "subscriber counts",
  "moderator:read:followers": "follower counts",
  "bits:read": "cheers in the activity feed",
  "channel:read:redemptions": "channel point redemptions in the activity feed",
  "channel:read:hype_train": "hype trains in the activity feed",
  "channel:read:goals": "creator goals",
  "channel:manage:redemptions": "channel point rewards and their queue",
} as const;
type TwitchStreamScope = keyof typeof scopeFeatures;
const streamScopes: readonly string[] = Object.keys(scopeFeatures);
const isStreamScope = (scope: string): scope is TwitchStreamScope => streamScopes.includes(scope);

const commandScopes = {
  update: "channel:manage:broadcast",
  marker: "channel:manage:broadcast",
  poll: "channel:manage:polls",
  end_poll: "channel:manage:polls",
  prediction: "channel:manage:predictions",
  lock_prediction: "channel:manage:predictions",
  resolve_prediction: "channel:manage:predictions",
  cancel_prediction: "channel:manage:predictions",
  commercial: "channel:edit:commercial",
  snooze_ad: "channel:manage:ads",
  raid: "channel:manage:raids",
  cancel_raid: "channel:manage:raids",
  shoutout: "moderator:manage:shoutouts",
  clip: "clips:edit",
} as const satisfies Record<TwitchStreamCommand["kind"], TwitchStreamScope>;

/** Which permission a read needs; managing also grants reading polls and predictions. */
const readScopes = {
  poll: ["channel:read:polls", "channel:manage:polls"],
  prediction: ["channel:read:predictions", "channel:manage:predictions"],
  ads: ["channel:read:ads"],
  subscribers: ["channel:read:subscriptions"],
  cheers: ["bits:read"],
  redemptions: ["channel:read:redemptions", "channel:manage:redemptions"],
  hypeTrain: ["channel:read:hype_train"],
  goals: ["channel:read:goals"],
} as const;

const grantMessage = (feature: string) =>
  `Your Twitch sign-in does not allow ${feature}. Sign in again to grant ${feature}; nothing was sent to Twitch.`;

export const TwitchStream = {
  /** Every permission the stream manager uses, requested with the owner's other tools in one consent. */
  requestedScopes: streamScopes,
  scope: (kind: TwitchStreamCommand["kind"]): TwitchStreamScope => commandScopes[kind],
  /** The owner-facing name of what `scope` unlocks, or `null` for a scope outside the stream manager. */
  feature: (scope: string): string | null => (isStreamScope(scope) ? scopeFeatures[scope] : null),
  grantMessage,
  broadcastAt,
  /** The permissions behind each read; managing also grants reading polls and predictions. */
  readScopes,
} as const;

/** The broadcast part from a Get Streams read: uptime is counted at `at`, the snapshot's `fetchedAt`. */
function broadcastAt(
  live: LedgerResult<TwitchStreamLive>,
  at: number,
): TwitchStreamSnapshot["broadcast"] {
  if (!live.ok) return { kind: "unavailable", message: live.error.message };
  if (live.value.kind === "offline") return { kind: "ready", value: { kind: "offline" } };
  return {
    kind: "ready",
    value: {
      ...live.value,
      uptimeSeconds: Math.max(0, Math.floor((at - Date.parse(live.value.startedAt)) / 1000)),
    },
  };
}

const settle = <T>(result: LedgerResult<T>): Part<T> =>
  result.ok
    ? { kind: "ready", value: result.value }
    : { kind: "unavailable", message: result.error.message };
const allowed = (scopes: readonly string[], needed: readonly string[]) =>
  needed.some((scope) => scopes.includes(scope));

/** How long a snapshot is reused, so repeated one-off reads (Refresh, several windows) reach Twitch once. */
export const twitchStreamSnapshotMs = 5_000;
const categoryCacheMs = 60_000;

/**
 * The owner's Stream Manager on their own channel, read and changed with their own Device Code grant. Snapshots are
 * cached briefly and coalesced; writes go one at a time, are never retried, and always invalidate the snapshot because
 * an unconfirmed write may still have happened.
 */
export function createOwnerStream(dependencies: {
  readonly source: TwitchStreamSource;
  readonly account: () => Promise<LedgerResult<TwitchAuthorizedAccount>>;
  readonly now: () => number;
  /** Where EventSub's activity is kept; the live stream manager adds to it and every snapshot shows it. */
  readonly activity?: TwitchStreamActivityLog;
  /** This broadcast's figures; viewer reads, the live stream manager and the owner's chat add to it. */
  readonly session?: TwitchStreamSessionLog;
  /** Channel point rewards and their queue; every snapshot shows the queue without reading Twitch. */
  readonly rewards?: OwnerRewards;
}) {
  const { source, now } = dependencies;
  const activity = dependencies.activity ?? createTwitchStreamActivityLog();
  const session = dependencies.session ?? createTwitchStreamSessionLog();
  const rewards = dependencies.rewards ?? null;
  const rewardQueue = (): TwitchRewardQueue =>
    rewards?.queue() ?? {
      kind: "unavailable",
      message: "The reward queue needs the standalone ghost-stream service with Twitch sign-in.",
    };
  /** Activity, session figures and the reward queue change without a Twitch read, so even a reused snapshot shows the latest. */
  const current = (snapshot: TwitchStreamSnapshot): TwitchStreamSnapshot => ({
    ...snapshot,
    activity: [...activity.list(snapshot.channelId)],
    session: session.view(snapshot.channelId, now()),
    rewards: rewardQueue(),
  });
  const withActivity = (
    result: LedgerResult<TwitchStreamSnapshot>,
  ): LedgerResult<TwitchStreamSnapshot> =>
    result.ok ? LedgerResult.ok(current(result.value)) : result;
  let cached: {
    revision: string;
    expires: number;
    result: LedgerResult<TwitchStreamSnapshot>;
  } | null = null;
  let loading: Promise<LedgerResult<TwitchStreamSnapshot>> | null = null;
  let generation = 0;
  let writing = false;
  const categories = LedgerCache.create<{ expires: number; value: TwitchStreamCategory[] }>(
    64,
    64,
    () => 1,
  );

  async function guarded<T>(
    scopes: readonly string[],
    needed: readonly string[],
    feature: string,
    read: () => Promise<LedgerResult<T>>,
  ): Promise<Part<T>> {
    if (!allowed(scopes, needed))
      return {
        kind: "unavailable",
        message: `Sign in again to grant ${feature}; ghost-stream did not ask Twitch.`,
      };
    return settle(await read());
  }

  async function load(
    account: TwitchAuthorizedAccount,
  ): Promise<LedgerResult<TwitchStreamSnapshot>> {
    const scopes = account.account.scopes;
    const [channel, live, followers, subscribers, poll, prediction, ads, goals] = await Promise.all(
      [
        source.channel(account),
        source.live(account),
        source.followers(account),
        guarded(scopes, readScopes.subscribers, "subscriber counts", () =>
          source.subscribers(account),
        ),
        guarded(scopes, readScopes.poll, "polls", () => source.poll(account)),
        guarded(scopes, readScopes.prediction, "predictions", () => source.prediction(account)),
        guarded(scopes, readScopes.ads, "the ad schedule", () => source.ads(account)),
        guarded(scopes, readScopes.goals, "creator goals", () => source.goals(account)),
      ],
    );
    if (!channel.ok) return channel;
    const at = now();
    if (live.ok) session.broadcast(account.identity.userId, live.value, at);
    const broadcast = broadcastAt(live, at);
    return LedgerResult.ok({
      channelId: account.identity.userId,
      login: channel.value.login,
      name: channel.value.name,
      info: channel.value.info,
      broadcast,
      followers: settle(followers),
      subscribers,
      poll,
      prediction,
      ads,
      missingScopes: streamScopes.filter((scope) => !scopes.includes(scope)),
      activity: [],
      goals,
      session: null,
      offlineImageUrl: channel.value.offlineImageUrl,
      rewards: { kind: "loading" },
      fetchedAt: new Date(at).toISOString(),
    });
  }

  return {
    activity,
    session,
    /** `snapshot` with the latest activity and session figures, which change without a Twitch read. */
    current,
    rewards,
    /** The reward queue as every snapshot shows it. */
    rewardQueue,
    /**
     * The stream manager, reused for a few seconds. `fresh` reads Twitch again without joining a read already under
     * way, which may predate the change that asked for it.
     */
    async snapshot(fresh = false): Promise<LedgerResult<TwitchStreamSnapshot>> {
      const account = await dependencies.account();
      if (!account.ok) return account;
      const revision = account.value.account.revision;
      if (fresh) {
        generation += 1;
        cached = null;
      } else {
        if (cached && cached.revision === revision && cached.expires > now())
          return withActivity(cached.result);
        if (loading) return withActivity(await loading);
      }
      const started = generation;
      const request = load(account.value).finally(() => {
        if (loading === request) loading = null;
      });
      loading = request;
      const result = await request;
      // A write that started meanwhile may have changed what this read saw; it is returned but not kept.
      if (started === generation)
        cached = { revision, expires: now() + twitchStreamSnapshotMs, result };
      return withActivity(result);
    },

    async categories(query: string): Promise<LedgerResult<TwitchStreamCategory[]>> {
      const typed = query.trim().toLowerCase();
      if (typed.length === 0 || typed.length > 100)
        return LedgerResult.error(
          "invalid_input",
          "Type 1 to 100 characters to search Twitch categories.",
        );
      const known = categories.get(typed);
      if (known && known.expires > now()) return LedgerResult.ok(known.value);
      const account = await dependencies.account();
      if (!account.ok) return account;
      const found = await source.categories(account.value, typed);
      if (found.ok) categories.set(typed, { expires: now() + categoryCacheMs, value: found.value });
      return found;
    },

    async act(command: TwitchStreamCommand): Promise<LedgerResult<TwitchStreamReceipt>> {
      if (writing)
        return LedgerResult.error(
          "invalid_input",
          "Another stream action is still waiting for Twitch. Wait for it to finish; this one was not sent.",
        );
      writing = true;
      try {
        const account = await dependencies.account();
        if (!account.ok) return account;
        const scope = commandScopes[command.kind];
        if (!account.value.account.scopes.includes(scope))
          return LedgerResult.error("access_denied", grantMessage(scopeFeatures[scope]));
        if (
          (command.kind === "raid" || command.kind === "shoutout") &&
          command.login.toLowerCase() === account.value.identity.login.toLowerCase()
        )
          return LedgerResult.error(
            "invalid_input",
            `You cannot ${command.kind === "raid" ? "raid" : "shout out"} your own channel. Choose another channel; nothing was sent.`,
          );
        // Any outcome, even an unconfirmed one, may have changed the channel: reads around it are not kept.
        generation += 1;
        cached = null;
        const result = await source.act(account.value, command);
        generation += 1;
        cached = null;
        return result;
      } finally {
        writing = false;
      }
    },
  };
}
export type OwnerStream = ReturnType<typeof createOwnerStream>;

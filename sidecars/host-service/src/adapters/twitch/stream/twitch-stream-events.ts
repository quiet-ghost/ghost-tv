import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { EventSubAttachment, EventSubSessions } from "../eventsub/eventsub-session";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchStreamLabelSchema } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import { twitchStreamEventSchema } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import type {
  TwitchStreamCondition,
  TwitchStreamEvent,
  TwitchStreamEventSource,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import { TwitchStreamActivityText } from "@ghost-stream/domain/twitch/stream/twitch-stream-activity.ts";
import type { TwitchStreamActivity } from "@ghost-stream/domain/twitch/stream/twitch-stream-activity.ts";
import { TwitchStreamGoals } from "@ghost-stream/domain/twitch/stream/twitch-stream-goals.ts";

/** EventSub sends RFC 3339 with up to nine fractional digits; the snapshot keeps milliseconds. */
const instant = z
  .string()
  .max(64)
  .transform((value, context) => {
    const at = Date.parse(value);
    if (!Number.isFinite(at)) {
      context.addIssue({ code: "custom", message: "not a time" });
      return z.NEVER;
    }
    return new Date(at).toISOString();
  });
type Notification = {
  readonly type: string;
  readonly event: unknown;
  /** Twitch's message ID, the same on a redelivery: activity items are kept once by it. */
  readonly messageId: string;
};

const id = z.string().min(1).max(128);
const count = z.number().int().nonnegative();
const seconds = (from: string, to: string) =>
  Math.max(0, Math.round((Date.parse(to) - Date.parse(from)) / 1000));
const pollEvent = z.object({
  id,
  broadcaster_user_id: twitchUserIdSchema,
  title: z.string().max(200),
  choices: z.array(z.object({ id, title: z.string().max(100), votes: count.optional() })).max(5),
  started_at: instant,
  ends_at: instant.optional(),
  ended_at: instant.optional(),
  status: z.enum(["completed", "archived", "terminated"]).optional(),
});
const predictionEvent = z.object({
  id,
  broadcaster_user_id: twitchUserIdSchema,
  title: z.string().max(200),
  outcomes: z
    .array(
      z.object({
        id,
        title: z.string().max(100),
        color: z
          .string()
          .transform((color) => color.toUpperCase())
          .pipe(z.enum(["BLUE", "PINK"])),
        users: count.nullish(),
        channel_points: count.nullish(),
      }),
    )
    .max(10),
  started_at: instant,
  locks_at: instant.optional(),
  locked_at: instant.optional(),
  ended_at: instant.optional(),
  winning_outcome_id: id.nullish(),
  status: z.enum(["resolved", "canceled"]).optional(),
});
const channelEvent = z.object({ broadcaster_user_id: twitchUserIdSchema });
const updateEvent = channelEvent.extend({
  title: z.string().max(1000),
  language: z.string().max(30),
  category_id: z.string().max(20),
  category_name: z.string().max(200),
  content_classification_labels: z.array(z.string().max(100)).max(20).default([]),
});
const adBreakEvent = channelEvent.extend({
  duration_seconds: count,
  started_at: instant.optional(),
  timestamp: instant.optional(),
});
const name = z.string().max(200);
const tier = z.string().max(20);
const followEvent = channelEvent.extend({ user_name: name });
const subscribeEvent = channelEvent.extend({ user_name: name, tier, is_gift: z.boolean() });
const giftEvent = channelEvent.extend({
  user_name: name.nullish(),
  total: count,
  tier,
  is_anonymous: z.boolean(),
});
const resubscribeEvent = channelEvent.extend({
  user_name: name,
  tier,
  message: z.object({ text: z.string().max(10_000) }).nullish(),
  cumulative_months: count,
});
const cheerEvent = channelEvent.extend({
  user_name: name.nullish(),
  is_anonymous: z.boolean(),
  message: z.string().max(10_000).nullish(),
  bits: count,
});
const raidEvent = z.object({
  from_broadcaster_user_name: name,
  to_broadcaster_user_id: twitchUserIdSchema,
  viewers: count,
});
const redemptionEvent = channelEvent.extend({
  user_name: name,
  user_input: z.string().max(10_000).nullish(),
  reward: z.object({ title: z.string().max(200) }),
});
/** A redemption add or update, for the reward queue. */
const redemptionStateEvent = channelEvent.extend({
  id,
  user_login: z.string().max(25),
  user_name: name,
  user_input: z.string().max(10_000).nullish(),
  status: z
    .string()
    .transform((status) => status.toLowerCase())
    .pipe(z.enum(["unfulfilled", "fulfilled", "canceled"])),
  reward: z.object({ id, title: z.string().max(200), cost: count }),
  redeemed_at: instant,
});
const redemptionTypes: readonly string[] = [
  "channel.channel_points_custom_reward_redemption.add",
  "channel.channel_points_custom_reward_redemption.update",
];
const hypeTrainEvent = channelEvent.extend({
  level: count,
  total: count,
  goal: count,
});
const goalEvent = channelEvent.extend({
  id,
  type: z.string().max(50),
  description: z.string().max(1000).default(""),
  current_amount: count,
  target_amount: count,
  started_at: instant,
});

/** An activity item in words, and the gift subs, bits or raiders it brought (1 otherwise). */
type ActivityText = Pick<TwitchStreamActivity, "kind" | "actor" | "detail" | "message"> & {
  readonly amount: number;
};
const actorName = (value: string | null | undefined) =>
  TwitchStreamActivityText.bounded(value, 100);

/**
 * A notification for the activity feed, in words; `gifted` for a gifted sub the gifter's item covers, `null` when the
 * payload is not readable.
 */
function activityText(notification: Notification): ActivityText | "gifted" | null {
  const { type, event } = notification;
  const { plural, tier: tierName, message } = TwitchStreamActivityText;
  switch (type) {
    case "channel.follow": {
      const parsed = followEvent.safeParse(event);
      return parsed.success
        ? {
            kind: "follow",
            actor: actorName(parsed.data.user_name),
            detail: "Followed",
            message: null,
            amount: 1,
          }
        : null;
    }
    case "channel.subscribe": {
      const parsed = subscribeEvent.safeParse(event);
      if (!parsed.success) return null;
      // Each gifted sub also arrives as a sub; the gifter's one item already shows them.
      if (parsed.data.is_gift) return "gifted";
      return {
        kind: "subscribe",
        actor: actorName(parsed.data.user_name),
        detail: tierName(parsed.data.tier),
        message: null,
        amount: 1,
      };
    }
    case "channel.subscription.gift": {
      const parsed = giftEvent.safeParse(event);
      if (!parsed.success) return null;
      return {
        kind: "gift",
        actor: parsed.data.is_anonymous ? null : actorName(parsed.data.user_name),
        detail: `${plural(parsed.data.total, "gift sub", "gift subs")} · ${tierName(parsed.data.tier)}`,
        message: null,
        amount: parsed.data.total,
      };
    }
    case "channel.subscription.message": {
      const parsed = resubscribeEvent.safeParse(event);
      if (!parsed.success) return null;
      return {
        kind: "resubscribe",
        actor: actorName(parsed.data.user_name),
        detail: `${plural(parsed.data.cumulative_months, "month", "months")} · ${tierName(parsed.data.tier)}`,
        message: message(parsed.data.message?.text),
        amount: 1,
      };
    }
    case "channel.cheer": {
      const parsed = cheerEvent.safeParse(event);
      if (!parsed.success) return null;
      return {
        kind: "cheer",
        actor: parsed.data.is_anonymous ? null : actorName(parsed.data.user_name),
        detail: plural(parsed.data.bits, "bit", "bits"),
        message: message(parsed.data.message),
        amount: parsed.data.bits,
      };
    }
    case "channel.raid": {
      const parsed = raidEvent.safeParse(event);
      return parsed.success
        ? {
            kind: "raid",
            actor: actorName(parsed.data.from_broadcaster_user_name),
            detail: plural(parsed.data.viewers, "viewer", "viewers"),
            message: null,
            amount: parsed.data.viewers,
          }
        : null;
    }
    case "channel.channel_points_custom_reward_redemption.add": {
      const parsed = redemptionEvent.safeParse(event);
      if (!parsed.success) return null;
      return {
        kind: "redemption",
        actor: actorName(parsed.data.user_name),
        detail: TwitchStreamActivityText.bounded(parsed.data.reward.title, 200) ?? "Custom reward",
        message: message(parsed.data.user_input),
        amount: 1,
      };
    }
    case "channel.hype_train.begin": {
      const parsed = hypeTrainEvent.safeParse(event);
      if (!parsed.success) return null;
      return {
        kind: "hype_train",
        actor: null,
        detail: `Level ${parsed.data.level} · ${parsed.data.total.toLocaleString("en-US")} / ${parsed.data.goal.toLocaleString("en-US")}`,
        message: null,
        amount: 1,
      };
    }
    default:
      return null;
  }
}

/** Types only the activity feed shows; follows and subs also change the counts. */
const activityOnlyTypes: readonly string[] = [
  "channel.subscription.gift",
  "channel.subscription.message",
  "channel.cheer",
  "channel.raid",
  "channel.hype_train.begin",
];
const activityTypes: readonly string[] = [
  "channel.follow",
  "channel.subscribe",
  "channel.channel_points_custom_reward_redemption.add",
  ...activityOnlyTypes,
];
const raidTarget = z.object({ to_broadcaster_user_id: twitchUserIdSchema });

/** Whether a notification is about the owner's own channel; a raid names it as the one raided. */
function owned(notification: Notification, channelId: TwitchUserId): boolean {
  const { type, event } = notification;
  if (type === "channel.raid") {
    const raid = raidTarget.safeParse(event);
    return raid.success && raid.data.to_broadcaster_user_id === channelId;
  }
  const channel = channelEvent.safeParse(event);
  return channel.success && channel.data.broadcaster_user_id === channelId;
}

type Phase<T extends { phase: string }> = T["phase"];
const pollPhases = {
  "channel.poll.begin": "begin",
  "channel.poll.progress": "progress",
  "channel.poll.end": "end",
} as const satisfies Record<string, Phase<Extract<TwitchStreamEvent, { kind: "poll" }>>>;
const predictionPhases = {
  "channel.prediction.begin": "begin",
  "channel.prediction.progress": "progress",
  "channel.prediction.lock": "lock",
  "channel.prediction.end": "end",
} as const satisfies Record<string, Phase<Extract<TwitchStreamEvent, { kind: "prediction" }>>>;
const isPollType = (type: string): type is keyof typeof pollPhases => type in pollPhases;
const isPredictionType = (type: string): type is keyof typeof predictionPhases =>
  type in predictionPhases;
const goalPhases = {
  "channel.goal.begin": "begin",
  "channel.goal.progress": "progress",
  "channel.goal.end": "end",
} as const satisfies Record<string, Phase<Extract<TwitchStreamEvent, { kind: "goal" }>>>;
const isGoalType = (type: string): type is keyof typeof goalPhases => type in goalPhases;

/** A notification's events in the stream manager's terms, or `null` when Twitch's payload is not readable. */
function streamEvents(
  notification: Notification,
  at: string,
  channelId: TwitchUserId,
): TwitchStreamEvent[] | null {
  const { event, type } = notification;
  if (!owned(notification, channelId)) return null;
  const build = (): z.input<typeof twitchStreamEventSchema> | null => {
    if (isPollType(type)) {
      const parsed = pollEvent.safeParse(event);
      if (!parsed.success) return null;
      const poll = parsed.data;
      const phase = pollPhases[type];
      return {
        kind: "poll",
        phase,
        at,
        poll: {
          id: poll.id,
          title: poll.title,
          status:
            phase === "end"
              ? poll.status === "archived"
                ? "ARCHIVED"
                : poll.status === "terminated"
                  ? "TERMINATED"
                  : "COMPLETED"
              : "ACTIVE",
          choices: poll.choices.map((choice) => ({
            id: choice.id,
            title: choice.title,
            votes: choice.votes ?? 0,
          })),
          durationSeconds: poll.ends_at
            ? seconds(poll.started_at, poll.ends_at)
            : seconds(poll.started_at, poll.ended_at ?? at),
          startedAt: poll.started_at,
          endedAt: phase === "end" ? (poll.ended_at ?? at) : null,
        },
      };
    }
    if (isPredictionType(type)) {
      const parsed = predictionEvent.safeParse(event);
      if (!parsed.success) return null;
      const prediction = parsed.data;
      const phase = predictionPhases[type];
      const lock = prediction.locks_at ?? prediction.locked_at;
      return {
        kind: "prediction",
        phase,
        at,
        prediction: {
          id: prediction.id,
          title: prediction.title,
          status:
            phase === "end"
              ? prediction.status === "canceled"
                ? "CANCELED"
                : "RESOLVED"
              : phase === "lock"
                ? "LOCKED"
                : "ACTIVE",
          winningOutcomeId: phase === "end" ? (prediction.winning_outcome_id ?? null) : null,
          outcomes: prediction.outcomes.map((outcome) => ({
            id: outcome.id,
            title: outcome.title,
            color: outcome.color,
            users: outcome.users ?? 0,
            points: outcome.channel_points ?? 0,
          })),
          windowSeconds: lock ? seconds(prediction.started_at, lock) : 0,
          createdAt: prediction.started_at,
          lockedAt: phase === "lock" ? (prediction.locked_at ?? at) : null,
          endedAt: phase === "end" ? (prediction.ended_at ?? at) : null,
        },
      };
    }
    if (isGoalType(type)) {
      const parsed = goalEvent.safeParse(event);
      if (!parsed.success) return null;
      const goal = parsed.data;
      return {
        kind: "goal",
        phase: goalPhases[type],
        at,
        goal: TwitchStreamGoals.from({
          id: goal.id,
          type: goal.type,
          description: goal.description,
          current: goal.current_amount,
          target: goal.target_amount,
          startedAt: goal.started_at,
        }),
      };
    }
    if (redemptionTypes.includes(type)) {
      const parsed = redemptionStateEvent.safeParse(event);
      if (!parsed.success) return null;
      const redemption = parsed.data;
      return {
        kind: "redemption",
        at,
        status: redemption.status,
        redemption: {
          id: redemption.id,
          rewardId: redemption.reward.id,
          rewardTitle:
            TwitchStreamActivityText.bounded(redemption.reward.title, 200) ?? "Custom reward",
          rewardCost: redemption.reward.cost,
          userLogin: redemption.user_login,
          userName: actorName(redemption.user_name) ?? redemption.user_login,
          input: TwitchStreamActivityText.message(redemption.user_input),
          redeemedAt: redemption.redeemed_at,
        },
      };
    }
    switch (type) {
      case "stream.online":
        return { kind: "online", at };
      case "stream.offline":
        return { kind: "offline", at };
      case "channel.follow":
        return { kind: "follow", at };
      case "channel.subscribe":
        return { kind: "subscribe", at };
      case "channel.update": {
        const parsed = updateEvent.safeParse(event);
        if (!parsed.success) return null;
        const update = parsed.data;
        return {
          kind: "update",
          at,
          title: update.title,
          language: update.language,
          category:
            update.category_id && update.category_id !== "0"
              ? { id: update.category_id, name: update.category_name || "Unknown category" }
              : null,
          labels: update.content_classification_labels.flatMap((label) => {
            const known = twitchStreamLabelSchema.safeParse(label);
            return known.success ? [known.data] : [];
          }),
        };
      }
      case "channel.ad_break.begin": {
        const parsed = adBreakEvent.safeParse(event);
        if (!parsed.success) return null;
        return {
          kind: "ad_break",
          at,
          startedAt: parsed.data.started_at ?? parsed.data.timestamp ?? at,
          durationSeconds: parsed.data.duration_seconds,
        };
      }
      default:
        return null;
    }
  };
  const built: z.input<typeof twitchStreamEventSchema>[] = [];
  if (!activityOnlyTypes.includes(type)) {
    const state = build();
    if (!state) return null;
    built.push(state);
  }
  if (activityTypes.includes(type)) {
    const text = activityText(notification);
    if (text === null) return null;
    if (text !== "gifted") {
      const { amount, ...words } = text;
      built.push({
        kind: "activity",
        at,
        activity: { id: notification.messageId, at, ...words },
        amount,
      });
    }
  }
  const parsed = z.array(twitchStreamEventSchema).safeParse(built);
  return parsed.success ? parsed.data : null;
}

const conditions = {
  broadcaster: (channel) => ({ broadcaster_user_id: channel }),
  broadcaster_moderator: (channel) => ({
    broadcaster_user_id: channel,
    moderator_user_id: channel,
  }),
  raid_target: (channel) => ({ to_broadcaster_user_id: channel }),
} as const satisfies Record<
  TwitchStreamCondition,
  (channel: TwitchUserId) => Readonly<Record<string, string>>
>;

/**
 * The owner's Stream Manager events on their own channel, with their own token, as one consumer of an EventSub
 * session (on the standalone host, the owner's shared one). A subscription Twitch refuses is skipped and reported,
 * never retried in a loop; Twitch's rate or transport limit skips the rest. A lost session, a revocation or a failed
 * create subscribes again with backoff, and each new `live` makes the caller read the snapshot afresh. Payloads are
 * parsed field by field; an unreadable one asks for a fresh read instead of dropping the subscriptions.
 */
export function createTwitchStreamEvents(sessions: EventSubSessions): TwitchStreamEventSource {
  return {
    connect(input) {
      const channel = input.channelId;
      const attachment: EventSubAttachment = sessions.session().attach({
        name: "stream",
        require: "available",
        retry: true,
        subscriptions: input.subscriptions.map((entry) => ({
          type: entry.type,
          version: entry.version,
          condition: conditions[entry.condition](channel),
        })),
        async token(force) {
          const authorized = await input.account(force);
          return authorized.ok ? LedgerResult.ok(authorized.value.tokens.accessToken) : authorized;
        },
        onState: (state) =>
          input.onState(
            state.kind === "live"
              ? { kind: "live", refused: state.refused.map((refused) => refused.type) }
              : state,
          ),
        onNotification(notification) {
          const at = instant.safeParse(notification.timestamp);
          if (!at.success) {
            attachment.fail("unavailable");
            return;
          }
          const events = streamEvents(
            {
              type: notification.request.type,
              event: notification.event,
              messageId: notification.messageId,
            },
            at.data,
            channel,
          );
          for (const event of events ?? [{ kind: "reread", at: at.data }]) input.onEvent(event);
        },
      });
      return { close: () => attachment.close() };
    },
  };
}

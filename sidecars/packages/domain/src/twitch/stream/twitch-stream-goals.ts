import { z } from "zod";

/** Creator goal kinds Twitch reports; `other` stands in for a kind this version does not know. */
export const twitchStreamGoalTypes = [
  "follower",
  "subscription",
  "subscription_count",
  "new_subscription",
  "new_subscription_count",
  "new_bit",
  "new_cheerer",
  "other",
] as const;
export const twitchStreamGoalTypeSchema = z.enum(twitchStreamGoalTypes);
export type TwitchStreamGoalType = z.infer<typeof twitchStreamGoalTypeSchema>;

/** At most this many active goals are shown; Twitch allows one per kind. */
export const twitchStreamGoalLimit = 20;

/**
 * One active creator goal, already in words: `label` names its kind ("Follower goal"), `description` is the owner's
 * own text or the label when they wrote none, `progress` reads "1,234 / 2,000 followers", `percent` "62%".
 * `fraction` (0 to 1) is only for drawing the bar.
 */
export const twitchStreamGoalSchema = z.object({
  id: z.string().min(1).max(128),
  type: twitchStreamGoalTypeSchema,
  label: z.string().min(1).max(40),
  description: z.string().min(1).max(200),
  current: z.number().int().nonnegative(),
  target: z.number().int().nonnegative(),
  progress: z.string().min(1).max(100),
  percent: z.string().min(1).max(10),
  fraction: z.number().min(0).max(1),
  startedAt: z.iso.datetime(),
});
export type TwitchStreamGoal = z.infer<typeof twitchStreamGoalSchema>;

const kinds = {
  follower: { label: "Follower goal", unit: "followers" },
  subscription: { label: "Subscription goal", unit: "sub points" },
  subscription_count: { label: "Subscriber goal", unit: "subs" },
  new_subscription: { label: "New sub goal", unit: "sub points" },
  new_subscription_count: { label: "New sub goal", unit: "new subs" },
  new_bit: { label: "Bits goal", unit: "bits" },
  new_cheerer: { label: "Cheerer goal", unit: "cheerers" },
  other: { label: "Goal", unit: "" },
} as const satisfies Record<TwitchStreamGoalType, { label: string; unit: string }>;

const known: readonly string[] = twitchStreamGoalTypes;
const isGoalType = (type: string): type is TwitchStreamGoalType => known.includes(type);

/** A goal as Twitch sends it (Helix and EventSub name the same fields differently; adapters map them here). */
export type TwitchStreamGoalInput = {
  readonly id: string;
  readonly type: string;
  readonly description: string;
  readonly current: number;
  readonly target: number;
  readonly startedAt: string;
};

const grouped = (value: number) => value.toLocaleString("en-US");

export const TwitchStreamGoals = {
  /** Twitch's goal in the words the owner sees. */
  from(input: TwitchStreamGoalInput): TwitchStreamGoal {
    const type = isGoalType(input.type) ? input.type : "other";
    const { label, unit } = kinds[type];
    const fraction = input.target > 0 ? Math.min(1, input.current / input.target) : 1;
    const description = input.description.trim().slice(0, 200);
    return {
      id: input.id,
      type,
      label,
      description: description.length > 0 ? description : label,
      current: input.current,
      target: input.target,
      progress: `${grouped(input.current)} / ${grouped(input.target)}${unit ? ` ${unit}` : ""}`,
      percent: `${Math.floor(fraction * 100)}%`,
      fraction,
      startedAt: new Date(Date.parse(input.startedAt)).toISOString(),
    };
  },
  /** Oldest first, as Twitch's creator dashboard lists them, within the limit. */
  ordered: (goals: readonly TwitchStreamGoal[]): TwitchStreamGoal[] =>
    goals
      .toSorted((left, right) => Date.parse(left.startedAt) - Date.parse(right.startedAt))
      .slice(0, twitchStreamGoalLimit),
} as const;

import { z } from "zod";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";

const helixId = z.string().min(1).max(128);
const moment = z.iso.datetime();
/** Twitch's custom reward limits (Create Custom Rewards). */
export const twitchRewardLimits = {
  title: 45,
  prompt: 200,
  /** Seven days, Twitch's longest global cooldown. */
  cooldownSeconds: 604_800,
  /** A channel holds at most 50 custom rewards. */
  rewards: 50,
  /** Pending redemptions kept and shown, newest first. */
  queue: 100,
  /** The longest viewer text kept. */
  input: 500,
} as const;

const optionalLimit = z.number().int().positive().nullable();

/**
 * One custom reward on the owner's channel. Twitch only lets the app that created a reward change it or fulfil its
 * redemptions: `manageable` says whether that app is ghost-stream.
 */
export const twitchRewardSchema = z.object({
  id: helixId,
  title: z.string().min(1).max(twitchRewardLimits.title),
  prompt: z.string().max(twitchRewardLimits.prompt),
  cost: z.number().int().positive(),
  /** `#RRGGBB`. */
  backgroundColor: z.string().regex(/^#[0-9A-Fa-f]{6}$/),
  enabled: z.boolean(),
  paused: z.boolean(),
  inStock: z.boolean(),
  userInputRequired: z.boolean(),
  /** `null` when the limit is off. */
  maxPerStream: optionalLimit,
  maxPerUserPerStream: optionalLimit,
  globalCooldownSeconds: optionalLimit,
  /** Redemptions are fulfilled at once and never wait in the queue. */
  skipQueue: z.boolean(),
  manageable: z.boolean(),
});
export type TwitchReward = z.infer<typeof twitchRewardSchema>;
/** A reward as Twitch describes it, before ghost-stream knows whether it may manage it. */
export type TwitchRewardRead = Omit<TwitchReward, "manageable">;

/** Every custom reward (`GET /api/stream/rewards`), manageable ones first, then by cost. */
export const twitchRewardsSchema = z.object({
  rewards: z.array(twitchRewardSchema).max(twitchRewardLimits.rewards),
});
export type TwitchRewards = z.infer<typeof twitchRewardsSchema>;

/** One pending redemption of a manageable reward. */
export const twitchRedemptionSchema = z.object({
  id: helixId,
  rewardId: helixId,
  rewardTitle: z.string().max(200),
  rewardCost: z.number().int().nonnegative(),
  userLogin: z.string().max(25),
  userName: z.string().max(100),
  /** What the viewer typed, for a reward that asks; `null` when they typed nothing. */
  input: z.string().max(twitchRewardLimits.input).nullable(),
  redeemedAt: moment,
});
export type TwitchRedemption = z.infer<typeof twitchRedemptionSchema>;

/**
 * The redemption queue in each stream snapshot: still being read, read (newest first; `more` when Twitch holds more
 * pending redemptions than are shown), or why it cannot be read.
 */
export const twitchRewardQueueSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("loading") }),
  z.object({
    kind: z.literal("ready"),
    redemptions: z.array(twitchRedemptionSchema).max(twitchRewardLimits.queue),
    more: z.boolean(),
  }),
  z.object({ kind: z.literal("unavailable"), message: z.string() }),
]);
export type TwitchRewardQueue = z.infer<typeof twitchRewardQueueSchema>;

export const twitchRedemptionStatusSchema = z.enum(["unfulfilled", "fulfilled", "canceled"]);
/** An EventSub redemption add or update on the owner's channel, already read from Twitch's payload. */
export const twitchRedemptionEventSchema = z.object({
  kind: z.literal("redemption"),
  at: z.iso.datetime({ offset: true }),
  status: twitchRedemptionStatusSchema,
  redemption: twitchRedemptionSchema,
});
export type TwitchRedemptionEvent = z.infer<typeof twitchRedemptionEventSchema>;

const rewardFields = {
  title: z.string().trim().min(1).max(twitchRewardLimits.title),
  prompt: z.string().trim().max(twitchRewardLimits.prompt),
  cost: z.number().int().min(1).max(1_000_000_000),
  backgroundColor: z.string().regex(/^#[0-9A-Fa-f]{6}$/),
  enabled: z.boolean(),
  userInputRequired: z.boolean(),
  maxPerStream: z.number().int().min(1).max(1_000_000).nullable(),
  maxPerUserPerStream: z.number().int().min(1).max(1_000_000).nullable(),
  globalCooldownSeconds: z.number().int().min(1).max(twitchRewardLimits.cooldownSeconds).nullable(),
  skipQueue: z.boolean(),
};
export const twitchRewardFieldsSchema = z.strictObject(rewardFields);
export type TwitchRewardFields = z.infer<typeof twitchRewardFieldsSchema>;
const redemptionRef = z.strictObject({ id: helixId, rewardId: helixId });

/** Reward and queue changes on the owner's own channel; commands carry no broadcaster IDs or tokens. */
export const twitchRewardCommandSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("create"), ...rewardFields }),
  z.strictObject({ kind: z.literal("update"), rewardId: helixId, ...rewardFields }),
  z.strictObject({ kind: z.literal("pause"), rewardId: helixId, paused: z.boolean() }),
  z.strictObject({ kind: z.literal("enable"), rewardId: helixId, enabled: z.boolean() }),
  z.strictObject({ kind: z.literal("delete"), rewardId: helixId }),
  /** Marks redemptions done; their points stay spent. */
  z.strictObject({
    kind: z.literal("complete"),
    redemptions: z.array(redemptionRef).min(1).max(twitchRewardLimits.queue),
  }),
  /** Cancels redemptions and gives the viewers their points back. */
  z.strictObject({
    kind: z.literal("refund"),
    redemptions: z.array(redemptionRef).min(1).max(twitchRewardLimits.queue),
  }),
]);
export type TwitchRewardCommand = z.infer<typeof twitchRewardCommandSchema>;

export const twitchRewardReceiptSchema = z.object({ message: z.string() });
export type TwitchRewardReceipt = z.infer<typeof twitchRewardReceiptSchema>;

/** A reward change Helix accepts: the fields to set, `isPaused` and `isEnabled` included. */
export type TwitchRewardPatch = Partial<TwitchRewardFields> & { readonly paused?: boolean };

/** Helix's channel point endpoints on the account's own channel. Writes are sent once and never retried. */
export type TwitchRewardsSource = {
  /** Every custom reward, or only the ones this app created. */
  rewards(
    account: TwitchAuthorizedAccount,
    manageableOnly: boolean,
  ): Promise<LedgerResult<TwitchRewardRead[]>>;
  /** One page of a reward's unfulfilled redemptions, newest first, and the cursor for the next. */
  redemptions(
    account: TwitchAuthorizedAccount,
    rewardId: string,
    after: string | null,
  ): Promise<LedgerResult<{ redemptions: TwitchRedemption[]; cursor: string | null }>>;
  create(
    account: TwitchAuthorizedAccount,
    fields: TwitchRewardFields,
  ): Promise<LedgerResult<TwitchRewardRead>>;
  update(
    account: TwitchAuthorizedAccount,
    rewardId: string,
    patch: TwitchRewardPatch,
  ): Promise<LedgerResult<TwitchRewardRead>>;
  remove(account: TwitchAuthorizedAccount, rewardId: string): Promise<LedgerResult<null>>;
  /** Fulfils or cancels up to 50 of one reward's redemptions; the IDs Twitch changed. */
  resolve(
    account: TwitchAuthorizedAccount,
    rewardId: string,
    ids: readonly string[],
    status: "FULFILLED" | "CANCELED",
  ): Promise<LedgerResult<string[]>>;
};

/** Reading rewards and their queue needs either permission; changing them needs the manage one. */
export const twitchRewardScopes = {
  read: ["channel:read:redemptions", "channel:manage:redemptions"],
  manage: "channel:manage:redemptions",
} as const;

const manageMessage =
  "Your Twitch sign-in does not allow managing channel point rewards. Sign in again to grant it; nothing was sent to Twitch.";
const outsideMessage = (title: string) =>
  `“${title}” was created outside ghost-stream (on Twitch or by another app), and Twitch only lets the app that created a reward change it or its queue. Recreate it here to manage its queue; nothing was sent.`;
/** Helix accepts at most 50 redemption IDs per update. */
const resolveBatch = 50;
/** Pages of 50 read per reward for the queue. */
const queuePages = 2;
const newestFirst = (a: TwitchRedemption, b: TwitchRedemption) =>
  Date.parse(b.redeemedAt) - Date.parse(a.redeemedAt) || (a.id < b.id ? -1 : 1);

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

/** A create or edit form's reward settings, without the command's own fields. */
function fieldsOf(
  command: Extract<TwitchRewardCommand, { kind: "create" | "update" }>,
): TwitchRewardFields {
  return {
    title: command.title,
    prompt: command.prompt,
    cost: command.cost,
    backgroundColor: command.backgroundColor,
    enabled: command.enabled,
    userInputRequired: command.userInputRequired,
    maxPerStream: command.maxPerStream,
    maxPerUserPerStream: command.maxPerUserPerStream,
    globalCooldownSeconds: command.globalCooldownSeconds,
    skipQueue: command.skipQueue,
  };
}

/**
 * The owner's channel point rewards and pending redemption queue, with their own grant. The queue is read from Helix
 * once (and again after a reconnect or a reward change), then kept current by EventSub's redemption add and update
 * events (`apply`), so each stream snapshot can carry it without reading Twitch. It is bounded to the newest 100.
 * Writes go one at a time and are never retried; an unconfirmed one may still have happened.
 */
export function createOwnerRewards(dependencies: {
  readonly source: TwitchRewardsSource;
  readonly account: () => Promise<LedgerResult<TwitchAuthorizedAccount>>;
}) {
  const { source } = dependencies;
  let queue: TwitchRewardQueue = { kind: "loading" };
  /** Whether a read has started since the last reset; until then the first `queue()` starts one. */
  let started = false;
  let channel: TwitchUserId | null = null;
  /** The rewards this app created, by ID, from the latest read: only their redemptions can be queued. */
  let manageable: ReadonlyMap<string, TwitchRewardRead> = new Map();
  /** Rewards seen in a full list that another app created, for a clear refusal without asking Twitch. */
  let outside: ReadonlyMap<string, string> = new Map();
  let reading: Promise<void> | null = null;
  let readAgain = false;
  /** Events applied while a read is under way, laid over its answer, which may predate them. */
  let during: { added: Map<string, TwitchRedemption>; removed: Set<string> } | null = null;
  /** Bumped by `reset`, so a read that started before it is dropped. */
  let generation = 0;
  let writing = false;
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of listeners) listener();
  };

  function ready(redemptions: readonly TwitchRedemption[], more: boolean): TwitchRewardQueue {
    const sorted = redemptions.toSorted(newestFirst);
    return {
      kind: "ready",
      redemptions: sorted.slice(0, twitchRewardLimits.queue),
      more: more || sorted.length > twitchRewardLimits.queue,
    };
  }

  async function load(account: TwitchAuthorizedAccount): Promise<TwitchRewardQueue> {
    const scopes = account.account.scopes;
    if (!twitchRewardScopes.read.some((scope) => scopes.includes(scope)))
      return {
        kind: "unavailable",
        message:
          "Sign in again to grant channel point redemptions; ghost-stream did not ask Twitch.",
      };
    const rewards = await source.rewards(account, true);
    if (!rewards.ok) return { kind: "unavailable", message: rewards.error.message };
    manageable = new Map(rewards.value.map((reward) => [reward.id, reward]));
    const pages = await Promise.all(
      rewards.value
        .filter((reward) => !reward.skipQueue)
        .map(async (reward) => {
          const found: TwitchRedemption[] = [];
          let after: string | null = null;
          for (let page = 0; page < queuePages; page += 1) {
            const answer = await source.redemptions(account, reward.id, after);
            if (!answer.ok) return answer;
            found.push(...answer.value.redemptions);
            after = answer.value.cursor;
            if (after === null) break;
          }
          return LedgerResult.ok({ found, more: after !== null });
        }),
    );
    const all: TwitchRedemption[] = [];
    let more = false;
    for (const page of pages) {
      if (!page.ok) return { kind: "unavailable", message: page.error.message };
      all.push(...page.value.found);
      more ||= page.value.more;
    }
    return ready(all, more);
  }

  async function read(): Promise<void> {
    const owned = generation;
    during = { added: new Map(), removed: new Set() };
    const account = await dependencies.account();
    if (owned !== generation) return;
    if (!account.ok) {
      queue = { kind: "unavailable", message: account.error.message };
      notify();
      return;
    }
    if (channel !== account.value.identity.userId) {
      channel = account.value.identity.userId;
      manageable = new Map();
      outside = new Map();
    }
    const loaded = await load(account.value);
    if (owned !== generation) return;
    const applied = during;
    during = null;
    if (loaded.kind === "ready" && applied) {
      const kept = loaded.redemptions.filter((item) => !applied.removed.has(item.id));
      const known = new Set(kept.map((item) => item.id));
      const added = [...applied.added.values()].filter(
        (item) => !known.has(item.id) && manageable.has(item.rewardId),
      );
      queue = ready([...kept, ...added], loaded.more);
    } else queue = loaded;
    notify();
  }

  /** Reads the queue from Twitch again; a read under way is followed by one more, so nothing it missed stays. */
  function resync(): Promise<void> {
    started = true;
    if (reading) {
      readAgain = true;
      return reading;
    }
    const owned = generation;
    const run: Promise<void> = (async () => {
      for (;;) {
        readAgain = false;
        await read();
        if (!readAgain || owned !== generation) break;
      }
    })().finally(() => {
      if (reading === run) reading = null;
    });
    reading = run;
    return run;
  }

  function remove(ids: ReadonlySet<string>) {
    if (during) for (const id of ids) during.removed.add(id);
    if (queue.kind !== "ready") return;
    const kept = queue.redemptions.filter((item) => !ids.has(item.id));
    if (kept.length === queue.redemptions.length) return;
    const hidden = queue.more;
    queue = { kind: "ready", redemptions: kept, more: hidden };
    notify();
    // Twitch holds more than was shown: read again to show the next ones.
    if (hidden && kept.length < twitchRewardLimits.queue / 2) void resync();
  }

  async function guarded(
    run: (account: TwitchAuthorizedAccount) => Promise<LedgerResult<TwitchRewardReceipt>>,
  ): Promise<LedgerResult<TwitchRewardReceipt>> {
    if (writing)
      return LedgerResult.error(
        "invalid_input",
        "Another reward change is still waiting for Twitch. Wait for it to finish; this one was not sent.",
      );
    writing = true;
    try {
      const account = await dependencies.account();
      if (!account.ok) return account;
      if (!account.value.account.scopes.includes(twitchRewardScopes.manage))
        return LedgerResult.error("access_denied", manageMessage);
      return await run(account.value);
    } finally {
      writing = false;
    }
  }

  /** A reward this app may change, or why not, without asking Twitch. */
  function changeable(rewardId: string): LedgerResult<null> {
    const title = outside.get(rewardId);
    if (title !== undefined) return LedgerResult.error("access_denied", outsideMessage(title));
    return LedgerResult.ok(null);
  }

  async function resolve(
    account: TwitchAuthorizedAccount,
    redemptions: readonly { readonly id: string; readonly rewardId: string }[],
    status: "FULFILLED" | "CANCELED",
  ): Promise<LedgerResult<TwitchRewardReceipt>> {
    const verb = status === "FULFILLED" ? "Completed" : "Refunded";
    const byReward = new Map<string, string[]>();
    for (const item of redemptions) {
      const known = changeable(item.rewardId);
      if (!known.ok) return known;
      const ids = byReward.get(item.rewardId) ?? [];
      if (!ids.includes(item.id)) ids.push(item.id);
      byReward.set(item.rewardId, ids);
    }
    const total = [...byReward.values()].reduce((sum, ids) => sum + ids.length, 0);
    let done = 0;
    let gone = 0;
    for (const [rewardId, ids] of byReward)
      for (let at = 0; at < ids.length; at += resolveBatch) {
        const batch = ids.slice(at, at + resolveBatch);
        const result = await source.resolve(account, rewardId, batch, status);
        // Twitch's definite answer that none of them is pending any more: they leave the queue.
        if (!result.ok && result.error.code === "not_found") {
          gone += batch.length;
          remove(new Set(batch));
          continue;
        }
        if (!result.ok) {
          // Stop at the first failure: an unconfirmed batch may have happened, so nothing after it is sent either.
          if (done === 0 && gone === 0) return result;
          return LedgerResult.error(
            result.error.code,
            `${verb} ${done} of ${plural(total, "redemption", "redemptions")}; the rest were not changed. ${result.error.message}`,
          );
        }
        done += result.value.length;
        // Twitch answers with the ones it changed; any others in the batch were not pending.
        remove(new Set(batch));
      }
    if (done === 0)
      return LedgerResult.error(
        "not_found",
        "None of those redemptions was still pending; they were already completed or refunded. Nothing changed.",
      );
    const already = gone > 0 ? ` ${plural(gone, "was", "were")} already handled.` : "";
    return LedgerResult.ok({
      message:
        status === "FULFILLED"
          ? `${verb} ${plural(done, "redemption", "redemptions")}.${already}`
          : `${verb} ${plural(done, "redemption", "redemptions")}; the viewers got their points back.${already}`,
    });
  }

  return {
    /** The queue for a snapshot; the first call starts reading it. */
    queue(): TwitchRewardQueue {
      if (!started) void resync();
      return queue;
    },
    resync,
    /** Forgets the queue until it is next asked for: without a watched EventSub session it would go stale. */
    reset() {
      generation += 1;
      started = false;
      reading = null;
      readAgain = false;
      during = null;
      queue = { kind: "loading" };
    },
    /** Calls `listener` whenever the queue changes; the returned function stops it. */
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    /** One EventSub redemption add or update. */
    apply(event: TwitchRedemptionEvent) {
      const item = event.redemption;
      if (event.status !== "unfulfilled") {
        remove(new Set([item.id]));
        return;
      }
      if (during) during.added.set(item.id, item);
      if (queue.kind !== "ready" || !manageable.has(item.rewardId)) return;
      if (queue.redemptions.some((known) => known.id === item.id)) return;
      queue = ready([item, ...queue.redemptions], queue.more);
      notify();
    },

    /** Every custom reward, marking the ones ghost-stream created. */
    async list(): Promise<LedgerResult<TwitchRewards>> {
      const account = await dependencies.account();
      if (!account.ok) return account;
      const scopes = account.value.account.scopes;
      if (!twitchRewardScopes.read.some((scope) => scopes.includes(scope)))
        return LedgerResult.error(
          "access_denied",
          "Your Twitch sign-in does not allow reading channel point rewards. Sign in again to grant it; ghost-stream did not ask Twitch.",
        );
      const [all, mine] = await Promise.all([
        source.rewards(account.value, false),
        source.rewards(account.value, true),
      ]);
      if (!all.ok) return all;
      if (!mine.ok) return mine;
      const ids = new Set(mine.value.map((reward) => reward.id));
      const rewards = all.value
        .map((reward): TwitchReward => ({ ...reward, manageable: ids.has(reward.id) }))
        .toSorted(
          (a, b) =>
            Number(b.manageable) - Number(a.manageable) ||
            a.cost - b.cost ||
            a.title.localeCompare(b.title),
        )
        .slice(0, twitchRewardLimits.rewards);
      outside = new Map(
        rewards.filter((reward) => !reward.manageable).map((reward) => [reward.id, reward.title]),
      );
      return LedgerResult.ok({ rewards });
    },

    act(command: TwitchRewardCommand): Promise<LedgerResult<TwitchRewardReceipt>> {
      return guarded(async (account) => {
        switch (command.kind) {
          case "complete":
            return resolve(account, command.redemptions, "FULFILLED");
          case "refund":
            return resolve(account, command.redemptions, "CANCELED");
          case "create": {
            const created = await source.create(account, fieldsOf(command));
            void resync();
            return created.ok
              ? LedgerResult.ok({ message: `Reward “${created.value.title}” created.` })
              : created;
          }
          case "update":
          case "pause":
          case "enable":
          case "delete": {
            const known = changeable(command.rewardId);
            if (!known.ok) return known;
            if (command.kind === "delete") {
              const removed = await source.remove(account, command.rewardId);
              void resync();
              return removed.ok
                ? LedgerResult.ok({
                    message: "Reward deleted. Its pending redemptions left the queue.",
                  })
                : removed;
            }
            const patch: TwitchRewardPatch =
              command.kind === "pause"
                ? { paused: command.paused }
                : command.kind === "enable"
                  ? { enabled: command.enabled }
                  : fieldsOf(command);
            const updated = await source.update(account, command.rewardId, patch);
            void resync();
            if (!updated.ok) return updated;
            const title = updated.value.title;
            return LedgerResult.ok({
              message:
                command.kind === "pause"
                  ? command.paused
                    ? `“${title}” paused; viewers cannot redeem it until you resume it.`
                    : `“${title}” resumed.`
                  : command.kind === "enable"
                    ? command.enabled
                      ? `“${title}” is on; viewers see it again.`
                      : `“${title}” is off; viewers no longer see it.`
                    : `Reward “${title}” saved.`,
            });
          }
        }
      });
    },
  };
}
export type OwnerRewards = ReturnType<typeof createOwnerRewards>;

import { expect, it } from "bun:test";
import { LedgerActor } from "../../ledger-profile";
import { LedgerResult } from "../../ledger-result";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { createOwnerRewards, twitchRewardQueueSchema } from "./twitch-stream-rewards";
import type {
  TwitchRedemption,
  TwitchRedemptionEvent,
  TwitchRewardFields,
  TwitchRewardPatch,
  TwitchRewardRead,
  TwitchRewardsSource,
} from "./twitch-stream-rewards";

const ownerId = twitchUserIdSchema.parse("1001");
const allScopes = ["channel:manage:redemptions", "channel:read:redemptions"];

function account(scopes: readonly string[]): TwitchAuthorizedAccount {
  return {
    identity: {
      userId: ownerId,
      actor: LedgerActor.owner,
      login: "sampleviewer",
      scopes,
      expiresInSeconds: 3600,
    },
    tokens: { accessToken: "owner-token", refreshToken: "unused" },
    account: {
      userId: ownerId,
      login: "sampleviewer",
      scopes: [...scopes],
      expiresAt: 2_000_000_000_000,
      validatedAt: 0,
      revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
      tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
    },
  };
}

const reward = (id: string, title: string, cost: number, skipQueue = false): TwitchRewardRead => ({
  id,
  title,
  prompt: "",
  cost,
  backgroundColor: "#9147FF",
  enabled: true,
  paused: false,
  inStock: true,
  userInputRequired: false,
  maxPerStream: null,
  maxPerUserPerStream: null,
  globalCooldownSeconds: null,
  skipQueue,
});

const redemption = (id: string, rewardId: string, second: number): TwitchRedemption => ({
  id,
  rewardId,
  rewardTitle: rewardId === "pick" ? "Pick the next slot" : "Hydrate",
  rewardCost: 5000,
  userLogin: "slotfan",
  userName: "SlotFan",
  input: rewardId === "pick" ? "Wanted Dead or a Wild" : null,
  redeemedAt: new Date(Date.parse("2026-11-10T12:00:00Z") + second * 1000).toISOString(),
});

const event = (
  item: TwitchRedemption,
  status: TwitchRedemptionEvent["status"] = "unfulfilled",
): TwitchRedemptionEvent => ({ kind: "redemption", at: item.redeemedAt, status, redemption: item });

const fields: TwitchRewardFields = {
  title: "Hydrate",
  prompt: "Drink some water",
  cost: 500,
  backgroundColor: "#31748F",
  enabled: true,
  userInputRequired: false,
  maxPerStream: null,
  maxPerUserPerStream: 1,
  globalCooldownSeconds: 300,
  skipQueue: false,
};

/** A fake Helix: ghost-stream manages `pick` and `water`; `vip` came from Twitch's own dashboard. */
function harness(scopes: readonly string[] = allScopes) {
  const queues = new Map<string, TwitchRedemption[]>([
    ["pick", [redemption("r1", "pick", 1), redemption("r3", "pick", 3)]],
    ["water", [redemption("r2", "water", 2)]],
  ]);
  const calls: string[] = [];
  const patches: TwitchRewardPatch[] = [];
  let gate: Promise<void> | null = null;
  let failResolveAfter = Number.POSITIVE_INFINITY;
  const mine = [reward("pick", "Pick the next slot", 5000), reward("water", "Hydrate", 500)];
  const source: TwitchRewardsSource = {
    rewards: async (_account, manageableOnly) => {
      calls.push(`rewards:${manageableOnly}`);
      return LedgerResult.ok(
        manageableOnly
          ? mine
          : [reward("vip", "VIP for a day", 100_000), ...mine, reward("auto", "Auto", 10, true)],
      );
    },
    redemptions: async (_account, rewardId, after) => {
      calls.push(`redemptions:${rewardId}:${after ?? "-"}`);
      if (gate) await gate;
      const items = (queues.get(rewardId) ?? []).toSorted(
        (a, b) => Date.parse(b.redeemedAt) - Date.parse(a.redeemedAt),
      );
      const start = after === null ? 0 : Number(after);
      const page = items.slice(start, start + 50);
      return LedgerResult.ok({
        redemptions: page,
        cursor: start + 50 < items.length ? String(start + 50) : null,
      });
    },
    create: async (_account, created) => {
      calls.push("create");
      return LedgerResult.ok({ ...reward("new", created.title, created.cost) });
    },
    update: async (_account, rewardId, patch) => {
      calls.push(`update:${rewardId}`);
      patches.push(patch);
      return LedgerResult.ok(reward(rewardId, "Hydrate", 500));
    },
    remove: async (_account, rewardId) => {
      calls.push(`remove:${rewardId}`);
      return LedgerResult.ok(null);
    },
    resolve: async (_account, rewardId, ids, status) => {
      calls.push(`resolve:${rewardId}:${ids.length}:${status}`);
      if (gate) await gate;
      if (failResolveAfter <= 0)
        return LedgerResult.error(
          "request_failed",
          "Twitch did not confirm completing the redemptions.",
        );
      failResolveAfter -= 1;
      const pending = queues.get(rewardId) ?? [];
      const changed = ids.filter((entry) => pending.some((item) => item.id === entry));
      if (changed.length === 0)
        return LedgerResult.error("not_found", "Twitch found none of those redemptions.");
      queues.set(
        rewardId,
        pending.filter((item) => !ids.includes(item.id)),
      );
      return LedgerResult.ok(changed);
    },
  };
  const rewards = createOwnerRewards({
    source,
    account: async () => LedgerResult.ok(account(scopes)),
  });
  let notified = 0;
  rewards.subscribe(() => {
    notified += 1;
  });
  return {
    rewards,
    calls,
    patches,
    queues,
    notified: () => notified,
    hold() {
      const held = Promise.withResolvers<void>();
      gate = held.promise;
      return () => {
        gate = null;
        held.resolve();
      };
    },
    failResolveAfter(batches: number) {
      failResolveAfter = batches;
    },
  };
}

const ids = (queue: ReturnType<ReturnType<typeof harness>["rewards"]["queue"]>) =>
  queue.kind === "ready" ? queue.redemptions.map((item) => item.id) : queue.kind;

it("reads the pending queue of manageable rewards once, newest first, and reports what it hides", async () => {
  const h = harness();
  h.queues.set(
    "pick",
    Array.from({ length: 130 }, (_, index) => redemption(`p${index}`, "pick", index)),
  );
  const loaded = Promise.withResolvers<void>();
  h.rewards.subscribe(() => loaded.resolve());
  // The first snapshot starts the read and shows it under way.
  expect(h.rewards.queue()).toEqual({ kind: "loading" });
  await loaded.promise;
  const queue = h.rewards.queue();
  expect(twitchRewardQueueSchema.parse(queue)).toEqual(queue);
  if (queue.kind !== "ready") throw new Error("the queue was not read");
  expect(queue.redemptions).toHaveLength(100);
  expect(queue.redemptions[0]?.id).toBe("p129");
  expect(queue.more).toBe(true);
  // Only manageable rewards, two pages each at most; nothing read twice for the snapshot that follows.
  expect(h.calls).toEqual([
    "rewards:true",
    "redemptions:pick:-",
    "redemptions:water:-",
    "redemptions:pick:50",
  ]);
  h.rewards.queue();
  expect(h.calls).toHaveLength(4);
});

it("follows EventSub: adds new redemptions of manageable rewards and drops resolved ones", async () => {
  const h = harness();
  await h.rewards.resync();
  expect(ids(h.rewards.queue())).toEqual(["r3", "r2", "r1"]);
  const fresh = redemption("r4", "pick", 4);
  h.rewards.apply(event(fresh));
  // Redelivered, and one for a reward another app made: neither changes the queue.
  h.rewards.apply(event(fresh));
  h.rewards.apply(event(redemption("v1", "vip", 5)));
  expect(ids(h.rewards.queue())).toEqual(["r4", "r3", "r2", "r1"]);
  h.rewards.apply(event(redemption("r2", "water", 2), "fulfilled"));
  h.rewards.apply(event(redemption("r1", "pick", 1), "canceled"));
  expect(ids(h.rewards.queue())).toEqual(["r4", "r3"]);
  expect(h.notified()).toBe(4);
});

it("keeps events that arrive while the queue is being read", async () => {
  const h = harness();
  await h.rewards.resync();
  const release = h.hold();
  const reading = h.rewards.resync();
  // Resolved on Twitch after the read began, and a new one Helix's answer does not include yet.
  h.rewards.apply(event(redemption("r3", "pick", 3), "fulfilled"));
  h.rewards.apply(event(redemption("r9", "water", 9)));
  release();
  await reading;
  expect(ids(h.rewards.queue())).toEqual(["r9", "r2", "r1"]);
});

it("completes and refunds per reward in batches of 50, never retrying, and says what is left", async () => {
  const h = harness();
  h.queues.set(
    "pick",
    Array.from({ length: 70 }, (_, index) => redemption(`p${index}`, "pick", index)),
  );
  await h.rewards.resync();
  const queue = h.rewards.queue();
  if (queue.kind !== "ready") throw new Error("the queue was not read");
  const all = queue.redemptions.map((item) => ({ id: item.id, rewardId: item.rewardId }));
  h.failResolveAfter(1);
  const partial = await h.rewards.act({ kind: "complete", redemptions: all });
  expect(partial.ok).toBe(false);
  if (partial.ok) throw new Error("the second batch failed");
  expect(partial.error.message).toStartWith("Completed 50 of 71 redemptions; the rest were not");
  expect(h.calls.filter((call) => call.startsWith("resolve"))).toEqual([
    "resolve:pick:50:FULFILLED",
    "resolve:pick:20:FULFILLED",
  ]);
  expect(ids(h.rewards.queue())).toHaveLength(21);
  h.failResolveAfter(Number.POSITIVE_INFINITY);
  const rest = await h.rewards.act({
    kind: "refund",
    redemptions: [
      { id: "r2", rewardId: "water" },
      { id: "r2", rewardId: "water" },
    ],
  });
  expect(rest).toEqual(
    LedgerResult.ok({ message: "Refunded 1 redemption; the viewers got their points back." }),
  );
  // Already handled on Twitch: Twitch's definite answer takes it off the queue too.
  const gone = await h.rewards.act({
    kind: "refund",
    redemptions: [{ id: "r2", rewardId: "water" }],
  });
  expect(gone.ok ? null : gone.error.code).toBe("not_found");
});

it("sends one reward change at a time and refuses without the manage permission", async () => {
  const h = harness();
  await h.rewards.resync();
  const release = h.hold();
  const first = h.rewards.act({ kind: "complete", redemptions: [{ id: "r1", rewardId: "pick" }] });
  const second = await h.rewards.act({ kind: "delete", rewardId: "water" });
  expect(second.ok ? null : second.error.message).toContain("this one was not sent");
  release();
  expect((await first).ok).toBe(true);
  expect(h.calls.filter((call) => call.startsWith("remove"))).toEqual([]);

  const readOnly = harness(["channel:read:redemptions"]);
  const refused = await readOnly.rewards.act({ kind: "create", ...fields });
  expect(refused.ok ? null : refused.error.code).toBe("access_denied");
  expect(readOnly.calls).toEqual([]);

  const none = harness([]);
  await none.rewards.resync();
  expect(none.rewards.queue().kind).toBe("unavailable");
  expect(none.calls).toEqual([]);
});

it("lists every reward, marks the manageable ones, and refuses to change another app's reward", async () => {
  const h = harness();
  const listed = await h.rewards.list();
  if (!listed.ok) throw new Error(listed.error.message);
  expect(listed.value.rewards.map((item) => [item.id, item.manageable])).toEqual([
    ["water", true],
    ["pick", true],
    ["auto", false],
    ["vip", false],
  ]);
  const before = h.calls.length;
  const refused = await h.rewards.act({ kind: "pause", rewardId: "vip", paused: true });
  expect(refused.ok ? null : refused.error.message).toContain(
    "“VIP for a day” was created outside ghost-stream",
  );
  expect(refused.ok ? null : refused.error.message).toContain("Recreate it here");
  expect(h.calls).toHaveLength(before);
});

it("creates, edits, pauses and deletes rewards, then reads the queue again", async () => {
  const h = harness();
  await h.rewards.resync();
  const created = await h.rewards.act({ kind: "create", ...fields });
  expect(created).toEqual(LedgerResult.ok({ message: "Reward “Hydrate” created." }));
  const edited = await h.rewards.act({ kind: "update", rewardId: "water", ...fields });
  expect(edited.ok).toBe(true);
  const paused = await h.rewards.act({ kind: "pause", rewardId: "water", paused: true });
  expect(paused.ok ? paused.value.message : null).toContain("paused");
  const off = await h.rewards.act({ kind: "enable", rewardId: "water", enabled: false });
  expect(off.ok ? off.value.message : null).toContain("is off");
  expect(h.patches).toEqual([fields, { paused: true }, { enabled: false }]);
  const deleted = await h.rewards.act({ kind: "delete", rewardId: "water" });
  expect(deleted.ok).toBe(true);
  await h.rewards.resync();
  expect(h.calls.filter((call) => call === "rewards:true").length).toBeGreaterThanOrEqual(3);
});

it("forgets the queue on reset and reads it again when next shown", async () => {
  const h = harness();
  await h.rewards.resync();
  h.rewards.reset();
  expect(h.rewards.queue()).toEqual({ kind: "loading" });
  await h.rewards.resync();
  expect(ids(h.rewards.queue())).toEqual(["r3", "r2", "r1"]);
});

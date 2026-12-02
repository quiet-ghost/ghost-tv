import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { TwitchStreamActivityText } from "@ghost-stream/domain/twitch/stream/twitch-stream-activity.ts";
import { twitchRewardLimits } from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import type {
  TwitchRedemption,
  TwitchRewardFields,
  TwitchRewardPatch,
  TwitchRewardRead,
  TwitchRewardsSource,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";

/** Fifty rewards or redemptions fit well inside this; anything larger is not a Helix reply worth reading. */
const maxBodyBytes = 512 * 1024;
const helix = "https://api.twitch.tv/helix/";
const rewardsPath = "channel_points/custom_rewards";
const redemptionsPath = "channel_points/custom_rewards/redemptions";

/** Plain JSON, as Twitch sends it. */
type Json = z.infer<ReturnType<typeof z.json>>;
type Method = "GET" | "POST" | "PATCH" | "DELETE";
type HelixRequest = {
  readonly method: Method;
  readonly path: string;
  /** Pairs, since Helix repeats `id` for several redemptions. */
  readonly query: readonly (readonly [string, string])[];
  readonly body: string | null;
};
/** What happened to one request: Twitch's reply, a definite refusal, its rate limit, or no answer at all. */
type HelixOutcome =
  | { readonly kind: "ok"; readonly json: Json | null }
  | { readonly kind: "refused"; readonly status: number; readonly message: string }
  | { readonly kind: "limited"; readonly until: number; readonly sent: boolean }
  | { readonly kind: "unknown" };

const errorBody = z.object({ message: z.string() });
const jsonText = z.string().transform((text, context) => {
  try {
    return z.json().parse(JSON.parse(text));
  } catch {
    context.addIssue({ code: "custom", message: "not JSON" });
    return z.NEVER;
  }
});
/** A reply body as JSON; empty or malformed bodies are `null`, which no reply schema accepts. */
const parseJson = (text: string): Json | null => {
  const parsed = jsonText.safeParse(text);
  return parsed.success ? parsed.data : null;
};

const id = z.string().min(1).max(128);
const count = z.number().int().nonnegative();
const rewardItem = z.object({
  id,
  title: z.string().min(1).max(200),
  prompt: z.string().max(1000).nullish(),
  cost: z.number().int().positive(),
  background_color: z.string().max(20).nullish(),
  is_enabled: z.boolean(),
  is_paused: z.boolean(),
  is_in_stock: z.boolean().default(true),
  is_user_input_required: z.boolean(),
  max_per_stream_setting: z.object({ is_enabled: z.boolean(), max_per_stream: count }),
  max_per_user_per_stream_setting: z.object({
    is_enabled: z.boolean(),
    max_per_user_per_stream: count,
  }),
  global_cooldown_setting: z.object({ is_enabled: z.boolean(), global_cooldown_seconds: count }),
  should_redemptions_skip_request_queue: z.boolean(),
});
const rewardsReply = z.object({ data: z.array(rewardItem).max(twitchRewardLimits.rewards) });
const oneReward = z.object({ data: z.array(rewardItem).min(1).max(1) });
const moment = z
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
const redemptionItem = z.object({
  id,
  user_login: z.string().max(25),
  user_name: z.string().max(200),
  user_input: z.string().max(10_000).nullish(),
  redeemed_at: moment,
  reward: z.object({ id, title: z.string().max(200), cost: count }),
});
const redemptionsReply = z.object({
  data: z.array(redemptionItem).max(50),
  pagination: z.object({ cursor: z.string().max(1000).optional() }).optional(),
});
const resolvedReply = z.object({ data: z.array(z.object({ id })).max(50) });

const limit = (enabled: boolean, value: number) => (enabled && value > 0 ? value : null);
const hex = /^#[0-9A-Fa-f]{6}$/;

function reward(item: z.infer<typeof rewardItem>): TwitchRewardRead {
  return {
    id: item.id,
    title:
      TwitchStreamActivityText.bounded(item.title, twitchRewardLimits.title) ?? "Custom reward",
    prompt: TwitchStreamActivityText.bounded(item.prompt, twitchRewardLimits.prompt) ?? "",
    cost: item.cost,
    backgroundColor:
      item.background_color && hex.test(item.background_color)
        ? item.background_color.toUpperCase()
        : "#9147FF",
    enabled: item.is_enabled,
    paused: item.is_paused,
    inStock: item.is_in_stock,
    userInputRequired: item.is_user_input_required,
    maxPerStream: limit(
      item.max_per_stream_setting.is_enabled,
      item.max_per_stream_setting.max_per_stream,
    ),
    maxPerUserPerStream: limit(
      item.max_per_user_per_stream_setting.is_enabled,
      item.max_per_user_per_stream_setting.max_per_user_per_stream,
    ),
    globalCooldownSeconds: limit(
      item.global_cooldown_setting.is_enabled,
      item.global_cooldown_setting.global_cooldown_seconds,
    ),
    skipQueue: item.should_redemptions_skip_request_queue,
  };
}

function redemption(item: z.infer<typeof redemptionItem>): TwitchRedemption {
  return {
    id: item.id,
    rewardId: item.reward.id,
    rewardTitle: TwitchStreamActivityText.bounded(item.reward.title, 200) ?? "Custom reward",
    rewardCost: item.reward.cost,
    userLogin: item.user_login,
    userName: TwitchStreamActivityText.bounded(item.user_name, 100) ?? item.user_login,
    input: TwitchStreamActivityText.message(item.user_input),
    redeemedAt: item.redeemed_at,
  };
}

/** Helix's body for a reward's settings; a limit that is off is sent as off, so it is cleared rather than kept. */
function rewardBody(fields: TwitchRewardPatch): string {
  const body: Record<string, string | number | boolean> = {};
  if (fields.title !== undefined) body.title = fields.title;
  if (fields.prompt !== undefined) body.prompt = fields.prompt;
  if (fields.cost !== undefined) body.cost = fields.cost;
  if (fields.backgroundColor !== undefined) body.background_color = fields.backgroundColor;
  if (fields.enabled !== undefined) body.is_enabled = fields.enabled;
  if (fields.paused !== undefined) body.is_paused = fields.paused;
  if (fields.userInputRequired !== undefined)
    body.is_user_input_required = fields.userInputRequired;
  if (fields.skipQueue !== undefined) body.should_redemptions_skip_request_queue = fields.skipQueue;
  if (fields.maxPerStream !== undefined) {
    body.is_max_per_stream_enabled = fields.maxPerStream !== null;
    if (fields.maxPerStream !== null) body.max_per_stream = fields.maxPerStream;
  }
  if (fields.maxPerUserPerStream !== undefined) {
    body.is_max_per_user_per_stream_enabled = fields.maxPerUserPerStream !== null;
    if (fields.maxPerUserPerStream !== null)
      body.max_per_user_per_stream = fields.maxPerUserPerStream;
  }
  if (fields.globalCooldownSeconds !== undefined) {
    body.is_global_cooldown_enabled = fields.globalCooldownSeconds !== null;
    if (fields.globalCooldownSeconds !== null)
      body.global_cooldown_seconds = fields.globalCooldownSeconds;
  }
  return JSON.stringify(body);
}

const broadcaster = (account: TwitchAuthorizedAccount) =>
  ["broadcaster_id", account.identity.userId] as const;

/** Twitch's refusal when another app's client ID created the reward. */
const otherClient = (message: string) => /client.?id/i.test(message);

/**
 * Helix for the owner's channel point rewards and their queue. Every request uses the account's own token on its own
 * channel; rate-limit headers block further requests until Twitch's reset, and writes are sent once: an unanswered
 * write is reported as unknown, never resent.
 */
export function createTwitchRewardsSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
  now: () => number,
): TwitchRewardsSource {
  const cooldowns = new Map<string, number>();
  const until = (response: Response) => {
    const seconds = Number(response.headers.get("Retry-After"));
    const reset = Number(response.headers.get("Ratelimit-Reset")) * 1000;
    const delay =
      Number.isFinite(seconds) && seconds > 0
        ? seconds * 1000
        : Number.isFinite(reset) && reset > now()
          ? reset - now()
          : 60_000;
    return now() + Math.min(3_600_000, Math.max(1000, delay));
  };

  async function readBody(response: Response): Promise<string | null> {
    if (!response.body) return "";
    const reader = response.body.getReader();
    const decoder = new TextDecoder("utf-8", { fatal: true });
    const chunks: string[] = [];
    let size = 0;
    try {
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done) break;
        size += chunk.value.byteLength;
        if (size > maxBodyBytes) {
          await reader.cancel();
          return null;
        }
        chunks.push(decoder.decode(chunk.value, { stream: true }));
      }
      chunks.push(decoder.decode());
      return chunks.join("");
    } finally {
      reader.releaseLock();
    }
  }

  async function send(
    account: TwitchAuthorizedAccount,
    request: HelixRequest,
  ): Promise<HelixOutcome> {
    const actor = account.identity.userId;
    const key = `${actor}:${request.method}:${request.path}`;
    for (const [entry, expiry] of cooldowns) if (expiry <= now()) cooldowns.delete(entry);
    const blocked = Math.max(cooldowns.get(actor) ?? 0, cooldowns.get(key) ?? 0);
    if (blocked > now()) return { kind: "limited", until: blocked, sent: false };
    const query = new URLSearchParams(request.query.map(([name, value]) => [name, value]));
    const headers = new Headers({
      Authorization: `Bearer ${account.tokens.accessToken}`,
      "Client-Id": clientId,
    });
    if (request.body !== null) headers.set("Content-Type", "application/json");
    let response: Response;
    try {
      response = await fetcher(
        new Request(`${helix}${request.path}${query.size > 0 ? `?${query}` : ""}`, {
          method: request.method,
          redirect: "error",
          signal: AbortSignal.timeout(10_000),
          headers,
          body: request.body,
        }),
      );
    } catch {
      return { kind: "unknown" };
    }
    // An exhausted bucket blocks every later request until Twitch refills it, not only the one that hit it.
    if (response.headers.get("Ratelimit-Remaining") === "0") cooldowns.set(actor, until(response));
    if (response.status === 429) {
      await response.body?.cancel();
      const at = until(response);
      cooldowns.set(response.headers.get("Ratelimit-Remaining") === "0" ? actor : key, at);
      return { kind: "limited", until: at, sent: true };
    }
    let text: string | null;
    try {
      text = await readBody(response);
    } catch {
      return { kind: "unknown" };
    }
    if (response.status >= 500 || text === null) return { kind: "unknown" };
    const reply = parseJson(text);
    if (response.status >= 200 && response.status < 300) return { kind: "ok", json: reply };
    const detail = errorBody.safeParse(reply);
    const message = detail.success
      ? detail.data.message.replaceAll(/\s+/g, " ").trim().slice(0, 200).replace(/\.$/, "")
      : "";
    return { kind: "refused", status: response.status, message };
  }

  const seconds = (at: number) => Math.max(1, Math.ceil((at - now()) / 1000));

  async function read<T>(
    account: TwitchAuthorizedAccount,
    subject: string,
    request: Omit<HelixRequest, "method" | "body">,
    schema: z.ZodType<T>,
  ): Promise<LedgerResult<T>> {
    const outcome = await send(account, { ...request, method: "GET", body: null });
    switch (outcome.kind) {
      case "limited":
        return LedgerResult.error(
          "twitch_rate_limited",
          `Twitch is limiting requests, so ${subject} was not read. Try again in ${seconds(outcome.until)} seconds.`,
        );
      case "unknown":
        return LedgerResult.error(
          "request_failed",
          `Twitch did not answer for ${subject}. It is read again on the next refresh.`,
        );
      case "refused":
        return LedgerResult.error(
          outcome.status === 401 || outcome.status === 403 ? "access_denied" : "request_failed",
          `Twitch did not share ${subject}${outcome.message ? `: ${outcome.message}` : ""}.`,
        );
      case "ok": {
        const parsed = schema.safeParse(outcome.json);
        return parsed.success
          ? LedgerResult.ok(parsed.data)
          : LedgerResult.error(
              "request_failed",
              `Twitch sent ${subject} in a form ghost-stream does not understand. It is read again on the next refresh.`,
            );
      }
    }
  }

  /** A write's outcome. Nothing here retries: an unanswered write may have happened. */
  async function write<T>(
    account: TwitchAuthorizedAccount,
    subject: string,
    request: HelixRequest,
    schema: z.ZodType<T>,
  ): Promise<LedgerResult<T>> {
    const outcome = await send(account, request);
    switch (outcome.kind) {
      case "limited":
        return LedgerResult.error(
          "twitch_rate_limited",
          outcome.sent
            ? `Twitch refused ${subject} at its rate limit. Try again in ${seconds(outcome.until)} seconds; nothing was retried.`
            : `Twitch is limiting requests, so ${subject} was not sent. Try again in ${seconds(outcome.until)} seconds.`,
        );
      case "unknown":
        return LedgerResult.error(
          "request_failed",
          `Twitch did not confirm ${subject}. It may still have happened: check your rewards before trying again. Nothing was retried.`,
        );
      case "refused": {
        const why = outcome.message ? `: ${outcome.message}` : "";
        if (outcome.status === 401)
          return LedgerResult.error(
            "access_denied",
            `Twitch refused ${subject}${why}. Sign in again to grant channel point rewards; nothing changed.`,
          );
        if (outcome.status === 403 && otherClient(outcome.message))
          return LedgerResult.error(
            "access_denied",
            `Twitch refused ${subject}: this reward was created outside ghost-stream, and only the app that created it can change it or its queue. Recreate it here to manage its queue; nothing changed.`,
          );
        if (outcome.status === 404 && request.path === redemptionsPath)
          return LedgerResult.error(
            "not_found",
            "Twitch found none of those redemptions still pending; they were already completed or refunded. Nothing changed.",
          );
        return LedgerResult.error(
          outcome.status === 403
            ? "access_denied"
            : outcome.status === 404
              ? "not_found"
              : "invalid_input",
          `Twitch refused ${subject}${why}. Nothing changed.`,
        );
      }
      case "ok": {
        const parsed = schema.safeParse(outcome.json);
        return parsed.success
          ? LedgerResult.ok(parsed.data)
          : LedgerResult.error(
              "request_failed",
              `Twitch accepted ${subject} but its reply was unreadable. Check your rewards before trying again; nothing was retried.`,
            );
      }
    }
  }

  return {
    async rewards(account, manageableOnly) {
      const reply = await read(
        account,
        manageableOnly ? "the rewards ghost-stream manages" : "your channel point rewards",
        {
          path: rewardsPath,
          query: [broadcaster(account), ["only_manageable_rewards", String(manageableOnly)]],
        },
        rewardsReply,
      );
      return reply.ok ? LedgerResult.ok(reply.value.data.map(reward)) : reply;
    },
    async redemptions(account, rewardId, after) {
      const reply = await read(
        account,
        "the reward queue",
        {
          path: redemptionsPath,
          query: [
            broadcaster(account),
            ["reward_id", rewardId],
            ["status", "UNFULFILLED"],
            ["sort", "NEWEST"],
            ["first", "50"],
            ...(after === null ? [] : [["after", after] as const]),
          ],
        },
        redemptionsReply,
      );
      if (!reply.ok) return reply;
      const cursor = reply.value.pagination?.cursor;
      return LedgerResult.ok({
        redemptions: reply.value.data.map(redemption),
        cursor: cursor && reply.value.data.length > 0 ? cursor : null,
      });
    },
    async create(account, fields: TwitchRewardFields) {
      const reply = await write(
        account,
        "creating the reward",
        {
          method: "POST",
          path: rewardsPath,
          query: [broadcaster(account)],
          body: rewardBody(fields),
        },
        oneReward,
      );
      if (!reply.ok) return reply;
      const [created] = reply.value.data;
      return created
        ? LedgerResult.ok(reward(created))
        : LedgerResult.error("request_failed", "Twitch did not return the new reward.");
    },
    async update(account, rewardId, patch) {
      const reply = await write(
        account,
        "saving the reward",
        {
          method: "PATCH",
          path: rewardsPath,
          query: [broadcaster(account), ["id", rewardId]],
          body: rewardBody(patch),
        },
        oneReward,
      );
      if (!reply.ok) return reply;
      const [updated] = reply.value.data;
      return updated
        ? LedgerResult.ok(reward(updated))
        : LedgerResult.error("request_failed", "Twitch did not return the saved reward.");
    },
    async remove(account, rewardId) {
      const reply = await write(
        account,
        "deleting the reward",
        {
          method: "DELETE",
          path: rewardsPath,
          query: [broadcaster(account), ["id", rewardId]],
          body: null,
        },
        z.unknown(),
      );
      return reply.ok ? LedgerResult.ok(null) : reply;
    },
    async resolve(account, rewardId, ids, status) {
      const reply = await write(
        account,
        status === "FULFILLED" ? "completing the redemptions" : "refunding the redemptions",
        {
          method: "PATCH",
          path: redemptionsPath,
          query: [
            broadcaster(account),
            ["reward_id", rewardId],
            ...ids.map((entry) => ["id", entry] as const),
          ],
          body: JSON.stringify({ status }),
        },
        resolvedReply,
      );
      return reply.ok ? LedgerResult.ok(reply.value.data.map((item) => item.id)) : reply;
    },
  };
}

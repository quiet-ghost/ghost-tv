import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import {
  TwitchStream,
  twitchStreamLabelSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type {
  TwitchStreamCommand,
  TwitchStreamReceipt,
  TwitchStreamSource,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import {
  TwitchStreamGoals,
  twitchStreamGoalLimit,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-goals.ts";

/** Twitch's replies are small; anything larger is not a Helix reply worth reading. */
const maxBodyBytes = 256 * 1024;
const helix = "https://api.twitch.tv/helix/";

/** Plain JSON, as Twitch sends and receives it. */
type Json = z.infer<ReturnType<typeof z.json>>;
type Method = "GET" | "POST" | "PATCH" | "DELETE";
/** A Helix request body: plain JSON built from validated command fields. */
type HelixBody = Record<string, Json>;
type HelixRequest = {
  readonly method: Method;
  readonly path: string;
  readonly query: Record<string, string>;
  readonly body: string | null;
};
/** What happened to one request: Twitch's reply, a definite refusal, its rate limit, or no answer at all. */
type HelixOutcome =
  | { readonly kind: "ok"; readonly status: number; readonly json: Json | null }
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
const parseJson = (text: string) => {
  const parsed = jsonText.safeParse(text);
  return parsed.success ? parsed.data : null;
};
const done = (message: string): TwitchStreamReceipt => ({ message, url: null });
const bodyOf = (body: HelixBody) => JSON.stringify(body);
const timestamp = z
  .union([z.number(), z.string()])
  .nullable()
  .optional()
  .transform((value): string | null => {
    // Twitch documents RFC 3339 for the ad schedule but has sent epoch seconds; empty or zero means none.
    if (value === null || value === undefined || value === "" || value === 0 || value === "0")
      return null;
    const seconds = z.coerce.number().int().positive().safeParse(value);
    const at = seconds.success ? seconds.data * 1000 : Date.parse(String(value));
    return Number.isFinite(at) ? new Date(at).toISOString() : null;
  });
const helixMoment = z
  .string()
  .nullable()
  .optional()
  .transform((value): string | null => {
    if (!value) return null;
    const at = Date.parse(value);
    return Number.isFinite(at) ? new Date(at).toISOString() : null;
  });
const refused = (code: LedgerFailure["code"], message: string) =>
  LedgerResult.error<TwitchStreamReceipt>(code, message);
const one = <T extends z.ZodType>(item: T) => z.object({ data: z.array(item).min(1).max(1) });
const optionalOne = <T extends z.ZodType>(item: T) => z.object({ data: z.array(item).max(1) });

const channelReply = one(
  z.object({
    broadcaster_login: z.string().regex(/^[a-zA-Z0-9_]{1,25}$/),
    broadcaster_name: z.string().min(1).max(100),
    broadcaster_language: z.string().max(30),
    game_id: z.string().max(20),
    game_name: z.string().max(200),
    title: z.string().max(1000),
    tags: z.array(z.string().max(25)).max(10).default([]),
    content_classification_labels: z.array(z.string().max(100)).max(20).default([]),
    is_branded_content: z.boolean().default(false),
  }),
);
const streamReply = optionalOne(
  z.object({
    viewer_count: z.number().int().nonnegative(),
    started_at: z.iso.datetime({ offset: true }),
    thumbnail_url: z.string().max(500),
  }),
);
const totalReply = z.object({ total: z.number().int().nonnegative() });
const subscriptionsReply = z.object({
  total: z.number().int().nonnegative(),
  points: z.number().int().nonnegative().default(0),
});
const pollItem = z.object({
  id: z.string().min(1).max(128),
  title: z.string().max(200),
  status: z.enum(["ACTIVE", "COMPLETED", "TERMINATED", "ARCHIVED", "MODERATED", "INVALID"]),
  choices: z
    .array(
      z.object({
        id: z.string().min(1).max(128),
        title: z.string().max(100),
        votes: z.number().int().nonnegative(),
      }),
    )
    .max(5),
  duration: z.number().int().nonnegative(),
  started_at: z.iso.datetime({ offset: true }),
  ended_at: helixMoment,
});
const predictionItem = z.object({
  id: z.string().min(1).max(128),
  title: z.string().max(200),
  status: z.enum(["ACTIVE", "LOCKED", "RESOLVED", "CANCELED"]),
  winning_outcome_id: z.string().max(128).nullable().optional(),
  outcomes: z
    .array(
      z.object({
        id: z.string().min(1).max(128),
        title: z.string().max(100),
        color: z.enum(["BLUE", "PINK"]),
        users: z.number().int().nonnegative(),
        channel_points: z.number().int().nonnegative(),
      }),
    )
    .max(10),
  prediction_window: z.number().int().nonnegative(),
  created_at: z.iso.datetime({ offset: true }),
  locked_at: helixMoment,
  ended_at: helixMoment,
});
const adsReply = one(
  z.object({
    next_ad_at: timestamp,
    last_ad_at: timestamp,
    duration: z.number().int().nonnegative().default(0),
    preroll_free_time: z.number().int().nonnegative().default(0),
    snooze_count: z.number().int().nonnegative().default(0),
    snooze_refresh_at: timestamp,
  }),
);
const categoriesReply = z.object({
  data: z
    .array(z.object({ id: z.string().regex(/^[0-9]{1,20}$/), name: z.string().min(1).max(200) }))
    .max(20),
});
const userReply = z.object({
  data: z
    .array(
      z.object({
        id: z.string().regex(/^[0-9]{1,20}$/),
        login: z.string(),
        display_name: z.string().max(100),
      }),
    )
    .max(1),
});
const commercialReply = one(
  z.object({
    length: z.number().int().nonnegative(),
    message: z.string().max(500).default(""),
    retry_after: z.number().int().nonnegative().default(0),
  }),
);
const snoozeReply = one(
  z.object({ snooze_count: z.number().int().nonnegative(), next_ad_at: timestamp }),
);
const markerReply = one(z.object({ position_seconds: z.number().int().nonnegative() }));
const clipReply = one(z.object({ id: z.string().min(1).max(200), edit_url: z.string().max(500) }));
const anyReply = z.unknown();
const goalsReply = z.object({
  data: z
    .array(
      z.object({
        id: z.string().min(1).max(128),
        type: z.string().max(50),
        description: z.string().max(1000).default(""),
        current_amount: z.number().int().nonnegative(),
        target_amount: z.number().int().nonnegative(),
        created_at: z.iso.datetime({ offset: true }),
      }),
    )
    .max(twitchStreamGoalLimit),
});
const offlineImageReply = z.object({
  data: z.array(z.object({ offline_image_url: z.string().max(500).default("") })).max(1),
});

/** `h:mm:ss` for a marker's position in the broadcast. */
const position = (seconds: number) => {
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  return `${hours}:${String(minutes).padStart(2, "0")}:${String(rest).padStart(2, "0")}`;
};
/** A clip editor link on Twitch itself, or none. */
const twitchLink = (url: string): string | null => {
  const parsed = z.url({ protocol: /^https$/ }).safeParse(url);
  if (!parsed.success) return null;
  const host = new URL(parsed.data).hostname;
  return host === "twitch.tv" || host.endsWith(".twitch.tv") ? parsed.data : null;
};

/** What a write changes, for its messages. */
const subjects = {
  update: "the stream info",
  marker: "the stream marker",
  poll: "the poll",
  end_poll: "ending the poll",
  prediction: "the prediction",
  lock_prediction: "locking the prediction",
  resolve_prediction: "resolving the prediction",
  cancel_prediction: "cancelling the prediction",
  commercial: "the ad break",
  snooze_ad: "snoozing the next ad",
  raid: "the raid",
  cancel_raid: "cancelling the raid",
  shoutout: "the shoutout",
  clip: "the clip",
} satisfies Record<TwitchStreamCommand["kind"], string>;

/**
 * Helix for the owner's Stream Manager. Every request uses the account's own token on its own channel; rate-limit
 * headers block further requests until Twitch's reset, and writes are sent once: an unanswered write is reported as
 * unknown, never resent.
 */
export function createTwitchStreamSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
  now: () => number,
): TwitchStreamSource {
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
    for (const [id, expiry] of cooldowns) if (expiry <= now()) cooldowns.delete(id);
    const blocked = Math.max(cooldowns.get(actor) ?? 0, cooldowns.get(key) ?? 0);
    if (blocked > now()) return { kind: "limited", until: blocked, sent: false };
    const query = new URLSearchParams(request.query);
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
    if (response.status >= 200 && response.status < 300)
      return { kind: "ok", status: response.status, json: reply };
    const detail = errorBody.safeParse(reply);
    const message = detail.success
      ? detail.data.message.replaceAll(/\s+/g, " ").trim().slice(0, 200).replace(/\.$/, "")
      : "";
    return { kind: "refused", status: response.status, message };
  }

  const seconds = (at: number) => Math.max(1, Math.ceil((at - now()) / 1000));

  /** A read's outcome; `subject` names what was read. */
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
          `Twitch is limiting requests, so ${subject} was not read. It is read again after ${seconds(outcome.until)} seconds.`,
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
    command: TwitchStreamCommand,
    request: HelixRequest,
    schema: z.ZodType<T>,
    receipt: (value: T) => TwitchStreamReceipt,
  ): Promise<LedgerResult<TwitchStreamReceipt>> {
    const subject = subjects[command.kind];
    const outcome = await send(account, request);
    switch (outcome.kind) {
      case "limited":
        return refused(
          "twitch_rate_limited",
          outcome.sent
            ? `Twitch refused ${subject} at its rate limit. Try again in ${seconds(outcome.until)} seconds; nothing was retried.`
            : `Twitch is limiting requests, so ${subject} was not sent. Try again in ${seconds(outcome.until)} seconds.`,
        );
      case "unknown":
        return refused(
          "request_failed",
          `Twitch did not confirm ${subject}. It may still have happened: check your channel before trying again. Nothing was retried.`,
        );
      case "refused": {
        const why = outcome.message ? `: ${outcome.message}` : "";
        if (outcome.status === 401) {
          const feature = TwitchStream.feature(TwitchStream.scope(command.kind)) ?? subject;
          return refused(
            "access_denied",
            `Twitch refused ${subject}${why}. Sign in again to grant ${feature}; nothing changed.`,
          );
        }
        return refused(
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
          ? LedgerResult.ok(receipt(parsed.data))
          : refused(
              "request_failed",
              `Twitch accepted ${subject} but its reply was unreadable. Check your channel before trying again; nothing was retried.`,
            );
      }
    }
  }

  /** A channel's user ID by login, for raids and shoutouts. */
  async function user(account: TwitchAuthorizedAccount, login: string) {
    const found = await read(
      account,
      `the channel @${login}`,
      { path: "users", query: { login: login.toLowerCase() } },
      userReply,
    );
    if (!found.ok) return found;
    const target = found.value.data[0];
    return target
      ? LedgerResult.ok(target)
      : LedgerResult.error<never>(
          "not_found",
          `No Twitch channel is named @${login}. Check the spelling; nothing was sent.`,
        );
  }

  return {
    async channel(account) {
      const [reply, offline] = await Promise.all([
        read(
          account,
          "your channel information",
          { path: "channels", query: { broadcaster_id: account.identity.userId } },
          channelReply,
        ),
        // Only for the offline preview: without it the panel shows a plain placeholder.
        read(
          account,
          "your offline image",
          { path: "users", query: { id: account.identity.userId } },
          offlineImageReply,
        ),
      ]);
      if (!reply.ok) return reply;
      const [channel] = reply.value.data;
      if (!channel)
        return LedgerResult.error("request_failed", "Twitch did not return your channel.");
      const labels = channel.content_classification_labels.flatMap((label) => {
        const known = twitchStreamLabelSchema.safeParse(label);
        return known.success ? [known.data] : [];
      });
      return LedgerResult.ok({
        login: channel.broadcaster_login,
        name: channel.broadcaster_name,
        info: {
          title: channel.title,
          category:
            channel.game_id && channel.game_id !== "0"
              ? { id: channel.game_id, name: channel.game_name || "Unknown category" }
              : null,
          tags: channel.tags,
          language: channel.broadcaster_language,
          labels,
          brandedContent: channel.is_branded_content,
        },
        offlineImageUrl: offline.ok
          ? twitchImage(offline.value.data[0]?.offline_image_url ?? "")
          : null,
      });
    },
    async live(account) {
      const reply = await read(
        account,
        "your live status",
        { path: "streams", query: { user_id: account.identity.userId, type: "live" } },
        streamReply,
      );
      if (!reply.ok) return reply;
      const [stream] = reply.value.data;
      if (!stream) return LedgerResult.ok({ kind: "offline" });
      return LedgerResult.ok({
        kind: "live",
        viewers: stream.viewer_count,
        startedAt: stream.started_at,
        thumbnailUrl: twitchThumbnail(stream.thumbnail_url, 320, 180),
        previewUrl: twitchThumbnail(stream.thumbnail_url, 640, 360),
      });
    },
    async followers(account) {
      const reply = await read(
        account,
        "your follower count",
        {
          path: "channels/followers",
          query: { broadcaster_id: account.identity.userId, first: "1" },
        },
        totalReply,
      );
      return reply.ok ? LedgerResult.ok(reply.value.total) : reply;
    },
    async subscribers(account) {
      return read(
        account,
        "your subscriber count",
        { path: "subscriptions", query: { broadcaster_id: account.identity.userId, first: "1" } },
        subscriptionsReply,
      );
    },
    async poll(account) {
      const reply = await read(
        account,
        "your polls",
        { path: "polls", query: { broadcaster_id: account.identity.userId, first: "1" } },
        optionalOne(pollItem),
      );
      if (!reply.ok) return reply;
      const [poll] = reply.value.data;
      return LedgerResult.ok(
        poll
          ? {
              id: poll.id,
              title: poll.title,
              status: poll.status,
              choices: poll.choices,
              durationSeconds: poll.duration,
              startedAt: new Date(Date.parse(poll.started_at)).toISOString(),
              endedAt: poll.ended_at,
            }
          : null,
      );
    },
    async prediction(account) {
      const reply = await read(
        account,
        "your predictions",
        { path: "predictions", query: { broadcaster_id: account.identity.userId, first: "1" } },
        optionalOne(predictionItem),
      );
      if (!reply.ok) return reply;
      const [prediction] = reply.value.data;
      return LedgerResult.ok(
        prediction
          ? {
              id: prediction.id,
              title: prediction.title,
              status: prediction.status,
              winningOutcomeId: prediction.winning_outcome_id || null,
              outcomes: prediction.outcomes.map((outcome) => ({
                id: outcome.id,
                title: outcome.title,
                color: outcome.color,
                users: outcome.users,
                points: outcome.channel_points,
              })),
              windowSeconds: prediction.prediction_window,
              createdAt: new Date(Date.parse(prediction.created_at)).toISOString(),
              lockedAt: prediction.locked_at,
              endedAt: prediction.ended_at,
            }
          : null,
      );
    },
    async ads(account) {
      const reply = await read(
        account,
        "your ad schedule",
        { path: "channels/ads", query: { broadcaster_id: account.identity.userId } },
        adsReply,
      );
      if (!reply.ok) return reply;
      const [schedule] = reply.value.data;
      if (!schedule) return LedgerResult.error("request_failed", "Twitch sent no ad schedule.");
      return LedgerResult.ok({
        nextAdAt: schedule.next_ad_at,
        lastAdAt: schedule.last_ad_at,
        durationSeconds: schedule.duration,
        prerollFreeSeconds: schedule.preroll_free_time,
        snoozeCount: schedule.snooze_count,
        snoozeRefreshAt: schedule.snooze_refresh_at,
      });
    },
    async goals(account) {
      const reply = await read(
        account,
        "your creator goals",
        { path: "goals", query: { broadcaster_id: account.identity.userId } },
        goalsReply,
      );
      return reply.ok
        ? LedgerResult.ok(
            TwitchStreamGoals.ordered(
              reply.value.data.map((goal) =>
                TwitchStreamGoals.from({
                  id: goal.id,
                  type: goal.type,
                  description: goal.description,
                  current: goal.current_amount,
                  target: goal.target_amount,
                  startedAt: goal.created_at,
                }),
              ),
            ),
          )
        : reply;
    },
    async categories(account, query) {
      const reply = await read(
        account,
        "matching categories",
        { path: "search/categories", query: { query, first: "20" } },
        categoriesReply,
      );
      return reply.ok
        ? LedgerResult.ok(
            reply.value.data.map((category) => ({ id: category.id, name: category.name })),
          )
        : reply;
    },
    async act(account, command) {
      const broadcaster = account.identity.userId;
      switch (command.kind) {
        case "update":
          return write(
            account,
            command,
            {
              method: "PATCH",
              path: "channels",
              query: { broadcaster_id: broadcaster },
              body: bodyOf({
                title: command.title,
                game_id: command.categoryId ?? "",
                broadcaster_language: command.language,
                tags: command.tags,
                // Every settable label is sent, so ones turned off are cleared rather than left as they were.
                content_classification_labels: twitchStreamLabelSchema.options.map((id) => ({
                  id,
                  is_enabled: command.labels.includes(id),
                })),
                is_branded_content: command.brandedContent,
              }),
            },
            anyReply,
            () => done("Stream info saved on Twitch."),
          );
        case "marker":
          return write(
            account,
            command,
            {
              method: "POST",
              path: "streams/markers",
              query: {},
              body: bodyOf({ user_id: broadcaster, description: command.description }),
            },
            markerReply,
            (reply) => done(`Marker added at ${position(reply.data[0]?.position_seconds ?? 0)}.`),
          );
        case "poll":
          return write(
            account,
            command,
            {
              method: "POST",
              path: "polls",
              query: {},
              body: bodyOf({
                broadcaster_id: broadcaster,
                title: command.title,
                choices: command.choices.map((title) => ({ title })),
                duration: command.durationSeconds,
              }),
            },
            anyReply,
            () => done(`Poll started: ${command.title}`),
          );
        case "end_poll":
          return write(
            account,
            command,
            {
              method: "PATCH",
              path: "polls",
              query: {},
              body: bodyOf({
                broadcaster_id: broadcaster,
                id: command.pollId,
                status: command.show ? "TERMINATED" : "ARCHIVED",
              }),
            },
            anyReply,
            () =>
              done(command.show ? "Poll ended; chat sees the results." : "Poll ended and hidden."),
          );
        case "prediction":
          return write(
            account,
            command,
            {
              method: "POST",
              path: "predictions",
              query: {},
              body: bodyOf({
                broadcaster_id: broadcaster,
                title: command.title,
                outcomes: command.outcomes.map((title) => ({ title })),
                prediction_window: command.windowSeconds,
              }),
            },
            anyReply,
            () => done(`Prediction started: ${command.title}`),
          );
        case "lock_prediction":
        case "cancel_prediction":
        case "resolve_prediction":
          return write(
            account,
            command,
            {
              method: "PATCH",
              path: "predictions",
              query: {},
              body: bodyOf({
                broadcaster_id: broadcaster,
                id: command.predictionId,
                ...(command.kind === "lock_prediction"
                  ? { status: "LOCKED" }
                  : command.kind === "cancel_prediction"
                    ? { status: "CANCELED" }
                    : { status: "RESOLVED", winning_outcome_id: command.outcomeId }),
              }),
            },
            anyReply,
            () =>
              done(
                command.kind === "lock_prediction"
                  ? "Prediction locked; no more predictions are taken."
                  : command.kind === "cancel_prediction"
                    ? "Prediction cancelled; every viewer's points were refunded."
                    : "Prediction resolved; the winners were paid out.",
              ),
          );
        case "commercial":
          return write(
            account,
            command,
            {
              method: "POST",
              path: "channels/commercial",
              query: {},
              body: bodyOf({ broadcaster_id: broadcaster, length: command.lengthSeconds }),
            },
            commercialReply,
            (reply) => {
              const ad = reply.data[0];
              const note = ad?.message ? ` ${ad.message}` : "";
              return done(
                `A ${ad?.length ?? command.lengthSeconds}-second ad break started.${note}${ad && ad.retry_after > 0 ? ` The next one can run in ${ad.retry_after} seconds.` : ""}`,
              );
            },
          );
        case "snooze_ad":
          return write(
            account,
            command,
            {
              method: "POST",
              path: "channels/ads/schedule/snooze",
              query: { broadcaster_id: broadcaster },
              body: null,
            },
            snoozeReply,
            (reply) => done(`Next ad snoozed. ${reply.data[0]?.snooze_count ?? 0} snoozes left.`),
          );
        case "raid": {
          const target = await user(account, command.login);
          if (!target.ok) return target;
          return write(
            account,
            command,
            {
              method: "POST",
              path: "raids",
              query: { from_broadcaster_id: broadcaster, to_broadcaster_id: target.value.id },
              body: null,
            },
            anyReply,
            () =>
              done(
                `Raid to ${target.value.display_name} is getting ready. Twitch sends your viewers in about 90 seconds, or press Raid Now on Twitch.`,
              ),
          );
        }
        case "cancel_raid":
          return write(
            account,
            command,
            { method: "DELETE", path: "raids", query: { broadcaster_id: broadcaster }, body: null },
            anyReply,
            () => done("Raid cancelled."),
          );
        case "shoutout": {
          const target = await user(account, command.login);
          if (!target.ok) return target;
          return write(
            account,
            command,
            {
              method: "POST",
              path: "chat/shoutouts",
              query: {
                from_broadcaster_id: broadcaster,
                to_broadcaster_id: target.value.id,
                moderator_id: broadcaster,
              },
              body: null,
            },
            anyReply,
            () => done(`Shoutout sent to ${target.value.display_name}.`),
          );
        }
        case "clip":
          return write(
            account,
            command,
            { method: "POST", path: "clips", query: { broadcaster_id: broadcaster }, body: null },
            clipReply,
            (reply) => {
              const clip = reply.data[0];
              return {
                message:
                  "Clip created. Twitch finishes it in a few seconds; open it to trim and title it.",
                url: clip ? twitchLink(clip.edit_url) : null,
              };
            },
          );
      }
    },
  };
}

/** A stream preview at `width` × `height` from Twitch's `{width}x{height}` template, on Twitch's image CDN only. */
function twitchThumbnail(template: string, width: number, height: number): string {
  const url = template.replace("{width}", String(width)).replace("{height}", String(height));
  return (
    twitchImage(url) ?? `https://static-cdn.jtvnw.net/ttv-static/404_preview-${width}x${height}.jpg`
  );
}

/** An image on Twitch's image CDN, or none (empty, elsewhere, or not a URL). */
function twitchImage(url: string): string | null {
  return url.startsWith("https://static-cdn.jtvnw.net/") && z.url().safeParse(url).success
    ? url
    : null;
}

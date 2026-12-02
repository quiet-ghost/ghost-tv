import { z } from "zod";
import {
  twitchChatMessageSchema,
  twitchChatModerationSchema,
  twitchChatSnapshotSchema,
  twitchChatStateSchema,
} from "./twitch-chat";
import type { TwitchChatSnapshot, TwitchChatMessage, TwitchChatModeration } from "./twitch-chat";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";

/** Deltas have an exact base cursor; a reconnect or cursor mismatch requires an authoritative full snapshot. */
export const twitchChatFrameSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("full"), snapshot: twitchChatSnapshotSchema }),
  z.object({
    kind: z.literal("delta"),
    channelId: twitchUserIdSchema,
    epoch: z.uuid(),
    baseRevision: z.number().int().nonnegative(),
    revision: z.number().int().nonnegative(),
    receivedCount: z.number().int().nonnegative(),
    retainedBytes: z
      .number()
      .int()
      .nonnegative()
      .max(1024 * 1024),
    state: twitchChatStateSchema,
    gaps: z.number().int().nonnegative(),
    added: z.array(twitchChatMessageSchema).max(1000),
    removed: z.array(z.string().min(1).max(128)).max(1000),
    /** Moderation entries added and pruned since the base revision; absent when none changed. */
    moderationAdded: z.array(twitchChatModerationSchema).max(200).optional(),
    moderationRemoved: z.array(z.string().min(1).max(128)).max(200).optional(),
  }),
]);
export type TwitchChatFrame = z.infer<typeof twitchChatFrameSchema>;
type TwitchChatDelta = Extract<TwitchChatFrame, { kind: "delta" }>;

/** Entries of `current` not in `previous`, and IDs of `previous` no longer in `current`, by ID. */
function changes<T extends { readonly id: string }>(previous: readonly T[], current: readonly T[]) {
  const oldIds = new Set(previous.map((entry) => entry.id));
  const currentIds = new Set(current.map((entry) => entry.id));
  return {
    added: current.filter((entry) => !oldIds.has(entry.id)),
    removed: previous.filter((entry) => !currentIds.has(entry.id)).map((entry) => entry.id),
  };
}

/** Chat messages are immutable by ID; updates change membership, append output, or replace the reader epoch. */
export const TwitchChatFrame = {
  between(previous: TwitchChatSnapshot | null, current: TwitchChatSnapshot): TwitchChatFrame {
    if (!previous || previous.epoch !== current.epoch || previous.channelId !== current.channelId)
      return { kind: "full", snapshot: current };
    const messages = changes(previous.messages, current.messages);
    const moderation = changes(previous.moderation ?? [], current.moderation ?? []);
    const delta: TwitchChatDelta = {
      kind: "delta",
      channelId: current.channelId,
      epoch: current.epoch,
      baseRevision: previous.revision,
      revision: current.revision,
      receivedCount: current.receivedCount,
      retainedBytes: current.retainedBytes,
      state: current.state,
      gaps: current.gaps,
      added: messages.added,
      removed: messages.removed,
    };
    if (moderation.added.length) delta.moderationAdded = moderation.added;
    if (moderation.removed.length) delta.moderationRemoved = moderation.removed;
    return delta;
  },
  apply(
    previous: TwitchChatSnapshot | null,
    frame: TwitchChatFrame,
  ): LedgerResult<TwitchChatSnapshot> {
    if (frame.kind === "full") {
      if (
        new Set(frame.snapshot.messages.map((message) => message.id)).size !==
          frame.snapshot.messages.length ||
        frame.snapshot.messages.some((message) => message.channelId !== frame.snapshot.channelId)
      )
        return LedgerResult.error(
          "request_failed",
          "Chat snapshot identity is inconsistent. Reconnect to resynchronize.",
        );
      const known = new Map<string, TwitchChatMessage>(
        previous?.epoch === frame.snapshot.epoch
          ? previous.messages.map((message) => [message.id, message])
          : [],
      );
      return LedgerResult.ok({
        ...frame.snapshot,
        messages: frame.snapshot.messages.map((message) => known.get(message.id) ?? message),
      });
    }
    if (
      !previous ||
      previous.epoch !== frame.epoch ||
      previous.channelId !== frame.channelId ||
      previous.revision !== frame.baseRevision ||
      frame.revision < frame.baseRevision ||
      frame.receivedCount < previous.receivedCount
    )
      return LedgerResult.error(
        "request_failed",
        "Chat stream cursor was lost. Reconnect to fetch retained history.",
      );
    const removed = new Set(frame.removed);
    const messages = [
      ...previous.messages.filter((message) => !removed.has(message.id)),
      ...frame.added,
    ];
    const prunedModeration = new Set(frame.moderationRemoved ?? []);
    const moderation: TwitchChatModeration[] = [
      ...(previous.moderation ?? []).filter((entry) => !prunedModeration.has(entry.id)),
      ...(frame.moderationAdded ?? []),
    ];
    if (
      messages.length > 1000 ||
      moderation.length > 200 ||
      new Set(messages.map((message) => message.id)).size !== messages.length ||
      new Set(moderation.map((entry) => entry.id)).size !== moderation.length ||
      messages.some((message) => message.channelId !== frame.channelId)
    )
      return LedgerResult.error(
        "request_failed",
        "Chat delta identity is inconsistent. Reconnect to resynchronize.",
      );
    const snapshot: TwitchChatSnapshot = {
      channelId: frame.channelId,
      epoch: frame.epoch,
      revision: frame.revision,
      receivedCount: frame.receivedCount,
      retainedBytes: frame.retainedBytes,
      state: frame.state,
      gaps: frame.gaps,
      messages,
    };
    if (previous.moderation || moderation.length) snapshot.moderation = moderation;
    return LedgerResult.ok(snapshot);
  },
} as const;

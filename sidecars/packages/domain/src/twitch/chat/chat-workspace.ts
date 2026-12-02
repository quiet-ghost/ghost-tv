import { z } from "zod";
import { twitchUserIdSchema, TwitchIdentity } from "../auth/twitch-identity";
import type {
  TwitchIdentity as Identity,
  TwitchRoster,
  TwitchUserId,
} from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { chatPreferencesRecordSchema, chatPreferencesSchema } from "./chat-preferences";
import type { ChatPreferences, ChatPreferencesRecord } from "./chat-preferences";
import { chatLogStatusSchema } from "./chat-logs";

export const chatWorkspaceLimits = {
  /**
   * A sanity bound on added channels for validation, not a product limit: past the chat socket's EventSub budget,
   * added channels are read over IRC (`chat-reader-plan.ts`).
   */
  channels: 500,
  /** Saved logs are held to the owner's size limit (`ChatLogSize`), not a message count. */
  logQueue: 500,
  logPage: 50,
} as const;
export const chatChannelLoginSchema = z
  .string()
  .trim()
  .toLowerCase()
  .regex(/^[a-z0-9_]{1,25}$/);
/** Configured channel aliases can precede public metadata resolution; arbitrary joins require a resolved login. */
export const chatChannelSchema = z.object({
  userId: twitchUserIdSchema,
  login: chatChannelLoginSchema.nullable(),
  name: z.string().min(1).max(100),
});
export type ChatChannel = z.infer<typeof chatChannelSchema>;
export const chatWorkspaceSchema = z.object({
  channels: z.array(chatChannelSchema).max(chatWorkspaceLimits.channels),
  settings: chatPreferencesRecordSchema,
});
export type ChatWorkspace = z.infer<typeof chatWorkspaceSchema>;
export const chatWorkspaceSnapshotSchema = chatWorkspaceSchema.extend({
  channelNotice: z.string().nullable(),
  logging: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("ready"), status: chatLogStatusSchema }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]),
});
export type ChatWorkspaceSnapshot = z.infer<typeof chatWorkspaceSnapshotSchema>;

/** Durable account customization is independent of revocable OAuth grant records and device layouts. */
export type ChatWorkspaceStore = {
  ensure(actor: TwitchUserId, initial: readonly ChatChannel[]): LedgerResult<ChatWorkspace>;
  read(actor: TwitchUserId): LedgerResult<ChatWorkspace | null>;
  preferences(
    actor: TwitchUserId,
    revision: number,
    value: ChatPreferences,
  ): LedgerResult<ChatPreferencesRecord>;
  watch(actor: TwitchUserId, channel: ChatChannel): LedgerResult<void>;
  describe(actor: TwitchUserId, channel: ChatChannel): LedgerResult<void>;
  actors(): LedgerResult<readonly TwitchUserId[]>;
  unwatch(actor: TwitchUserId, channel: TwitchUserId): LedgerResult<void>;
  /**
   * Saves the added channels in `order`, which must name every channel added now, each once; otherwise nothing moves
   * (`chat_conflict`).
   */
  reorder(actor: TwitchUserId, order: readonly TwitchUserId[]): LedgerResult<void>;
  /** The added channels' IDs earliest-added first, whatever their saved order. */
  added(actor: TwitchUserId): LedgerResult<readonly TwitchUserId[]>;
};

/** This policy grants public-chat destinations only; pool/giveaway authority uses the roster and grants. */
export type TwitchChatAccess = {
  channels(identity: Identity): LedgerResult<readonly TwitchUserId[]>;
  authorize(identity: Identity, channel: TwitchUserId): LedgerResult<void>;
  changed(actor: TwitchUserId): void;
  onChange(listener: (actor: TwitchUserId) => void): () => void;
};
export function createTwitchChatAccess(
  store: ChatWorkspaceStore,
  roster: TwitchRoster,
): TwitchChatAccess {
  const listeners = new Set<(actor: TwitchUserId) => void>();
  const channels = (identity: Identity): LedgerResult<readonly TwitchUserId[]> => {
    // New actors start with the install's channel when they can run its tools.
    const enrolled = roster.channels();
    if (!enrolled.ok) return enrolled;
    const initial = enrolled.value.flatMap((channel): ChatChannel[] =>
      TwitchIdentity.canManagePool(identity, channel.userId)
        ? [{ userId: channel.userId, login: channel.login, name: channel.login }]
        : [],
    );
    const result = store.ensure(identity.userId, initial);
    return result.ok
      ? LedgerResult.ok(result.value.channels.map((channel) => channel.userId))
      : result;
  };
  return {
    channels,
    authorize(identity, channel) {
      const result = channels(identity);
      if (!result.ok) return result;
      return result.value.includes(channel)
        ? LedgerResult.ok(undefined)
        : LedgerResult.error(
            "access_denied",
            "Add this Twitch channel to your monitored channels before using chat tools.",
          );
    },
    changed(actor) {
      for (const listener of listeners) listener(actor);
    },
    onChange(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

/** Settings updates use their own revision, never the OAuth refresh revision. */
export const chatSettingsCommandSchema = z.strictObject({
  expectedRevision: z.number().int().nonnegative(),
  preferences: chatPreferencesSchema,
});

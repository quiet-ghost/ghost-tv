import { z } from "zod";
import { LedgerResult } from "../ledger-result.ts";
import type { TwitchIdentity, TwitchUserId } from "../twitch/auth/twitch-identity.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import {
  chatChannelLoginSchema,
  chatChannelSchema,
  chatWorkspaceLimits,
} from "../twitch/chat/chat-workspace.ts";
import type { ChatWorkspaceStore, TwitchChatAccess } from "../twitch/chat/chat-workspace.ts";
import { chatReaderRouteSchema } from "../twitch/chat/chat-reader-plan.ts";
import type { HostOwnerStore } from "./host-owner.ts";
import type { HostWorkspaceStore } from "./host-workspaces.ts";

/**
 * A channel this device's owner reads chat in: their own, the host's channel of a workspace they joined, or one they
 * added by login (`monitored`, read-only unless their own Twitch role there allows more).
 */
export const ownerChatChannelSchema = z.object({
  userId: twitchUserIdSchema,
  login: z.string(),
  kind: z.enum(["own", "joined", "monitored"]),
  /**
   * How the service reads this channel's chat: EventSub, or anonymous read-only IRC for added channels past the chat
   * socket's EventSub budget. Absent where the service does not say.
   */
  reader: chatReaderRouteSchema.optional(),
});
export type OwnerChatChannel = z.infer<typeof ownerChatChannelSchema>;

/**
 * The channels the owner added to chat (`/api/chat/monitored`). `limit` is a sanity bound
 * (`chatWorkspaceLimits.channels`), not the EventSub budget: channels past that are read over IRC.
 */
export const ownerChatMonitoredSchema = z.object({
  channels: z.array(chatChannelSchema).max(chatWorkspaceLimits.channels),
  limit: z.number().int().positive(),
});
export type OwnerChatMonitored = z.infer<typeof ownerChatMonitoredSchema>;
export const ownerChatMonitorInputSchema = z.strictObject({ login: chatChannelLoginSchema });

/**
 * Standalone mode reads chat with the device owner's own token only (specs/standalone-host.md, "Personal Twitch tokens
 * stay on their own device"): the owner's channel first, then each joined workspace's channel, then the channels they
 * added (saved under the owner's Twitch user ID), without duplicates.
 */
export function ownerChatChannels(
  owner: HostOwnerStore,
  workspaces: HostWorkspaceStore,
  monitored: Pick<ChatWorkspaceStore, "read">,
): LedgerResult<readonly OwnerChatChannel[]> {
  const record = owner.read();
  if (!record.ok) return record;
  if (!record.value)
    return LedgerResult.error("access_denied", "Sign in with Twitch before opening chat.");
  const joined = workspaces.list();
  if (!joined.ok) return joined;
  const channels: OwnerChatChannel[] = [
    { userId: record.value.userId, login: record.value.login, kind: "own" },
  ];
  for (const workspace of joined.value)
    if (!channels.some((channel) => channel.userId === workspace.host.userId))
      channels.push({ userId: workspace.host.userId, login: workspace.host.login, kind: "joined" });
  const added = monitored.read(record.value.userId);
  if (!added.ok) return added;
  for (const channel of added.value?.channels ?? [])
    if (!channels.some((known) => known.userId === channel.userId))
      channels.push({
        userId: channel.userId,
        login: channel.login ?? channel.name,
        kind: "monitored",
      });
  return LedgerResult.ok(channels);
}

/** The chat service's access policy for the owner alone; `changed` re-reads channels after a join or leave. */
export function createOwnerChatAccess(
  channels: () => LedgerResult<readonly OwnerChatChannel[]>,
): TwitchChatAccess {
  const listeners = new Set<(actor: TwitchUserId) => void>();
  const owned = (identity: TwitchIdentity): LedgerResult<readonly TwitchUserId[]> => {
    if (identity.actor.role !== "owner")
      return LedgerResult.error(
        "access_denied",
        "Chat is read with your own Twitch sign-in on your own device.",
      );
    const list = channels();
    if (!list.ok) return list;
    if (list.value[0]?.userId !== identity.userId)
      return LedgerResult.error("access_denied", "Only this device's owner reads chat here.");
    return LedgerResult.ok(list.value.map((channel) => channel.userId));
  };
  return {
    channels: owned,
    authorize(identity, channel) {
      const list = owned(identity);
      if (!list.ok) return list;
      return list.value.includes(channel)
        ? LedgerResult.ok(undefined)
        : LedgerResult.error(
            "access_denied",
            "Chat is available for your channel, the workspaces you joined and the channels you added.",
          );
    },
    changed(actor) {
      for (const listener of listeners) listener(actor);
    },
    onChange(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

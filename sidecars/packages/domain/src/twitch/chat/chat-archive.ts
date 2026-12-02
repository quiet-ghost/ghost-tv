import { LedgerResult } from "../../ledger-result";
import type { LedgerFailure } from "../../ledger-result";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChatMessage, TwitchChatRedaction } from "./twitch-chat";
import type { ChatLogBefore, ChatLogEntry, ChatLogQuery, ChatLogStore } from "./chat-logs";
import { ChatLogging } from "./chat-preferences";
import { chatWorkspaceLimits } from "./chat-workspace";
import type { ChatWorkspaceStore } from "./chat-workspace";

/** The channels an actor records saved logs for, read when queued messages are written. */
export type ChatArchiveChannels = (actor: TwitchUserId) => LedgerResult<readonly TwitchUserId[]>;

/** Browser-session actors record the channels they monitor in their workspace. */
const watchedChannels =
  (workspace: ChatWorkspaceStore): ChatArchiveChannels =>
  (actor) => {
    const current = workspace.read(actor);
    return current.ok
      ? LedgerResult.ok(current.value?.channels.map((channel) => channel.userId) ?? [])
      : current;
  };

/**
 * One server archive batches public messages; source deletions flush queued predecessors before redaction. Messages
 * from a channel the actor stopped reading while they were queued are dropped at flush (`channels`).
 */
export function createChatArchive(
  store: ChatLogStore,
  workspace: ChatWorkspaceStore,
  now: () => string,
  channels: ChatArchiveChannels = watchedChannels(workspace),
) {
  const queue: ChatLogEntry[] = [];
  const failures = new Map<TwitchUserId, LedgerFailure>();
  // A failed deletion is recovered by clearing that channel, not by forgetting its redaction.
  // At most the private actors' monitored channels can reach this set while SQLite is unavailable.
  const redactions = new Map<TwitchUserId, TwitchUserId>();
  let closed = false;
  let nextRecovery = 0;
  const flush = () => {
    for (const [channelId, actor] of redactions) {
      const cleared = store.redact({ kind: "clear", channelId }, now());
      if (cleared.ok) {
        redactions.delete(channelId);
        const gap = store.gap(actor, now());
        if (!gap.ok) failures.set(actor, gap.error);
        else failures.delete(actor);
      }
    }
    if (!queue.length) return;
    const readable = new Map<TwitchUserId, readonly TwitchUserId[] | null>();
    const entries = queue.splice(0).filter((entry) => {
      let allowed = readable.get(entry.actor);
      if (allowed === undefined) {
        const read = channels(entry.actor);
        if (!read.ok) failures.set(entry.actor, read.error);
        allowed = read.ok ? read.value : null;
        readable.set(entry.actor, allowed);
      }
      return allowed?.includes(entry.message.channelId) ?? false;
    });
    if (!entries.length) return;
    const result = store.append(entries, now());
    if (!result.ok) for (const entry of entries) failures.set(entry.actor, result.error);
  };
  const timer = setInterval(() => {
    flush();
    if (Date.parse(now()) >= nextRecovery) {
      nextRecovery = Date.parse(now()) + 5000;
      if (!redactions.size)
        for (const actor of failures.keys()) if (store.gap(actor, now()).ok) failures.delete(actor);
    }
  }, 250);
  return {
    message(actor: TwitchUserId, message: TwitchChatMessage) {
      if (closed || failures.has(actor) || redactions.size) return;
      const preferences = workspace.read(actor);
      if (!preferences.ok) {
        failures.set(actor, preferences.error);
        return;
      }
      const policy = preferences.value?.settings.preferences.logging;
      // Off, or a channel the policy leaves out ("only chosen channels", or turned off in "all").
      if (!policy || !ChatLogging.records(policy, message.channelId)) return;
      const status = store.status(actor);
      if (!status.ok) {
        failures.set(actor, status.error);
        return;
      }
      if (status.value.blocked) return;
      if (queue.length >= chatWorkspaceLimits.logQueue) {
        failures.set(actor, {
          code: "storage_unavailable",
          message:
            "Saved-log capture was overloaded. Some messages were omitted; capture will resume with a recorded gap.",
        });
        return;
      }
      queue.push({ actor, generation: status.value.generation, message });
    },
    redact(actor: TwitchUserId, event: TwitchChatRedaction) {
      if (closed) return;
      flush();
      const result = store.redact(event, now());
      if (!result.ok) {
        redactions.set(event.channelId, actor);
        failures.set(actor, result.error);
      }
    },
    gap(actor: TwitchUserId) {
      if (closed) return;
      const state = store.status(actor);
      if (!state.ok) {
        failures.set(actor, state.error);
        return;
      }
      if (state.value.policy.kind === "on" || state.value.messages > 0) {
        const result = store.gap(actor, now());
        if (!result.ok) failures.set(actor, result.error);
      }
    },
    status(actor: TwitchUserId) {
      if (redactions.size)
        return LedgerResult.error(
          "storage_unavailable",
          "Saved logs are paused while a failed Twitch deletion is recovered. Affected channel history will be cleared before logs become available.",
        );
      const failure = failures.get(actor);
      return failure ? LedgerResult.error(failure.code, failure.message) : store.status(actor);
    },
    search(actor: TwitchUserId, query: ChatLogQuery) {
      const failure = failures.get(actor);
      if (closed || failure || redactions.size)
        return LedgerResult.error(
          "storage_unavailable",
          failure?.message ??
            "Saved chat logs are temporarily unavailable while capture or deletion recovery finishes. Retry shortly.",
        );
      return store.search(actor, query, now());
    },
    /** A channel's saved messages before `before`, under the same recovery guard as search. */
    history(actor: TwitchUserId, channel: TwitchUserId, before: ChatLogBefore, limit: number) {
      const failure = failures.get(actor);
      if (closed || failure || redactions.size)
        return LedgerResult.error(
          "storage_unavailable",
          failure?.message ??
            "Saved chat history is temporarily unavailable while capture or deletion recovery finishes. Retry shortly.",
        );
      return store.history(actor, channel, before, limit, now());
    },
    clear(actor: TwitchUserId) {
      if (closed)
        return LedgerResult.error(
          "request_failed",
          "Chat logging is shutting down. Retry after the server restarts.",
        );
      const result = store.clear(actor);
      if (result.ok) {
        for (let index = queue.length - 1; index >= 0; index--)
          if (queue[index]?.actor === actor) queue.splice(index, 1);
        failures.delete(actor);
      }
      return result;
    },
    clearChannel(actor: TwitchUserId, channel: TwitchUserId) {
      if (closed)
        return LedgerResult.error(
          "request_failed",
          "Chat logging is shutting down. Retry after the server restarts.",
        );
      for (let index = queue.length - 1; index >= 0; index--) {
        const entry = queue[index];
        if (entry?.actor === actor && entry.message.channelId === channel) queue.splice(index, 1);
      }
      return store.clearChannel(actor, channel);
    },
    flush,
    maintain() {
      if (closed) return;
      const result = store.prune(now());
      if (!result.ok) console.error("chat_log_retention_failure", { code: result.error.code });
    },
    close() {
      if (closed) return;
      closed = true;
      clearInterval(timer);
      flush();
      if (failures.size || redactions.size)
        console.error("chat_archive_close_incomplete", {
          actors: failures.size,
          redactions: redactions.size,
        });
    },
  };
}
export type ChatArchive = ReturnType<typeof createChatArchive>;

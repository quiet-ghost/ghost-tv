import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  ChatPreferences,
  chatPreferencesSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import {
  chatChannelSchema,
  chatWorkspaceLimits,
} from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type {
  ChatWorkspace,
  ChatWorkspaceStore,
} from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { reorderMonitored } from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createLocalReadCache } from "../../local-read-cache";

const settingsRow = z.object({ revision: z.number().int().nonnegative(), payload: z.string() });
const watchRow = z.object({ channel_id: twitchUserIdSchema, payload: z.string() });
function saved<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("chat_workspace_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Chat customization could not be read or saved. Existing settings remain stored; check server availability and retry.",
    );
  }
}

/** Settings use compare-and-swap revisions; watch membership never changes financial-profile authority. */
export function createLocalChatWorkspace(sqlite: Database): ChatWorkspaceStore {
  const cache = createLocalReadCache<ChatWorkspace>(sqlite, 8, 8, () => 1);
  const fresh = (actor: string): ChatWorkspace | null => {
    const raw = sqlite
      .query("SELECT revision, payload FROM twitch_chat_preferences WHERE actor_id = ?")
      .get(actor);
    if (raw === null) return null;
    const row = settingsRow.parse(raw);
    const channels = sqlite
      .query(
        "SELECT channel_id, payload FROM twitch_chat_watches WHERE actor_id = ? ORDER BY position, rowid",
      )
      .all(actor)
      .map((value) => {
        const stored = watchRow.parse(value);
        const channel = chatChannelSchema.parse(JSON.parse(stored.payload));
        if (channel.userId !== stored.channel_id)
          throw new Error("Chat watch identity columns disagree");
        return channel;
      });
    return {
      channels,
      settings: {
        revision: row.revision,
        preferences: chatPreferencesSchema.parse(JSON.parse(row.payload)),
      },
    };
  };
  const mutate = <T>(work: () => LedgerResult<T>) =>
    saved(() => {
      const result = sqlite.transaction(work).immediate();
      if (result.ok) cache.clear();
      return result;
    });
  return {
    actors() {
      return saved(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT actor_id FROM twitch_chat_preferences")
            .all()
            .map((row) => z.object({ actor_id: twitchUserIdSchema }).parse(row).actor_id),
        ),
      );
    },
    describe(actor, channel) {
      return mutate(() => {
        sqlite
          .query("UPDATE twitch_chat_watches SET payload = ? WHERE actor_id = ? AND channel_id = ?")
          .run(JSON.stringify(chatChannelSchema.parse(channel)), actor, channel.userId);
        return LedgerResult.ok(undefined);
      });
    },
    ensure(actor, initial) {
      return saved(() => {
        const known = cache.get(actor) ?? fresh(actor);
        if (known) {
          cache.set(actor, known);
          return LedgerResult.ok(known);
        }
        return mutate(() => {
          const existing = fresh(actor);
          if (existing) return LedgerResult.ok(existing);
          const settings = { revision: 0, preferences: ChatPreferences.defaults() };
          sqlite
            .query(
              "INSERT INTO twitch_chat_preferences (actor_id, revision, payload) VALUES (?, 0, ?)",
            )
            .run(actor, JSON.stringify(settings.preferences));
          sqlite
            .query("INSERT OR IGNORE INTO twitch_chat_log_state (actor_id) VALUES (?)")
            .run(actor);
          for (const [position, channel] of initial
            .slice(0, chatWorkspaceLimits.channels)
            .entries())
            sqlite
              .query(
                "INSERT OR IGNORE INTO twitch_chat_watches (actor_id, channel_id, payload, position) VALUES (?, ?, ?, ?)",
              )
              .run(
                actor,
                channel.userId,
                JSON.stringify(chatChannelSchema.parse(channel)),
                position,
              );
          return LedgerResult.ok({ channels: [...initial], settings });
        });
      });
    },
    read(actor) {
      return saved(() => {
        const result = cache.get(actor) ?? fresh(actor);
        if (result) cache.set(actor, result);
        return LedgerResult.ok(result);
      });
    },
    preferences(actor, revision, preferences) {
      return mutate(() => {
        const current = fresh(actor);
        if (!current || current.settings.revision !== revision)
          return LedgerResult.error(
            "chat_conflict",
            "Chat settings changed in another device. Reload the saved settings before applying your changes.",
          );
        const value = chatPreferencesSchema.parse(preferences);
        sqlite
          .query("UPDATE twitch_chat_preferences SET revision = ?, payload = ? WHERE actor_id = ?")
          .run(revision + 1, JSON.stringify(value), actor);
        if (JSON.stringify(value.logging) !== JSON.stringify(current.settings.preferences.logging))
          sqlite
            .query(
              "UPDATE twitch_chat_log_state SET generation = generation + 1 WHERE actor_id = ?",
            )
            .run(actor);
        return LedgerResult.ok({ revision: revision + 1, preferences: value });
      });
    },
    watch(actor, channel) {
      return mutate(() => {
        const current = fresh(actor);
        if (!current)
          return LedgerResult.error(
            "invalid_input",
            "Open the chat workspace before adding a channel.",
          );
        if (
          !current.channels.some((entry) => entry.userId === channel.userId) &&
          current.channels.length >= chatWorkspaceLimits.channels
        )
          return LedgerResult.error(
            "invalid_input",
            `Chat follows at most ${chatWorkspaceLimits.channels} added channels. Remove one before adding another.`,
          );
        sqlite
          .query(
            "INSERT INTO twitch_chat_watches (actor_id, channel_id, payload, position) VALUES (?, ?, ?, (SELECT COALESCE(MAX(position), -1) + 1 FROM twitch_chat_watches WHERE actor_id = ?)) ON CONFLICT(actor_id, channel_id) DO UPDATE SET payload = excluded.payload",
          )
          .run(actor, channel.userId, JSON.stringify(chatChannelSchema.parse(channel)), actor);
        return LedgerResult.ok(undefined);
      });
    },
    unwatch(actor, channel) {
      return mutate(() => {
        sqlite
          .query("DELETE FROM twitch_chat_watches WHERE actor_id = ? AND channel_id = ?")
          .run(actor, channel);
        return LedgerResult.ok(undefined);
      });
    },
    reorder(actor, order) {
      return mutate(() => {
        const current = fresh(actor);
        if (!current)
          return LedgerResult.error("invalid_input", "Open chat before reordering its channels.");
        const ordered = reorderMonitored(current.channels, order);
        if (!ordered.ok) return ordered;
        // Only the tab order moves; rows keep their rowid, the order they were added in.
        for (const [position, channel] of ordered.value.entries())
          sqlite
            .query(
              "UPDATE twitch_chat_watches SET position = ? WHERE actor_id = ? AND channel_id = ?",
            )
            .run(position, actor, channel.userId);
        return LedgerResult.ok(undefined);
      });
    },
    added(actor) {
      return saved(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT channel_id FROM twitch_chat_watches WHERE actor_id = ? ORDER BY rowid")
            .all(actor)
            .map((row) => z.object({ channel_id: twitchUserIdSchema }).parse(row).channel_id),
        ),
      );
    },
  };
}

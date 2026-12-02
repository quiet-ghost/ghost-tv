import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { ChatChannel, ChatWorkspaceStore, TwitchChatAccess } from "./chat-workspace";
import type { ChatPreferences } from "./chat-preferences";
import { LedgerResult } from "../../ledger-result";
import type { ChatArchive } from "./chat-archive";
import type { ChatLogQuery } from "./chat-logs";
import type { TwitchChatService } from "./twitch-chat-service";

/** Only resolved public descriptors cross the Helix boundary into monitored-channel persistence. */
export type ChatChannelSource = {
  resolve(
    account: TwitchAuthorizedAccount,
    query:
      | { readonly kind: "login"; readonly value: string }
      | { readonly kind: "ids"; readonly values: readonly TwitchUserId[] },
  ): Promise<LedgerResult<readonly ChatChannel[]>>;
};

/** One actor-wide watched set serves multiple device-local layouts without borrowing broadcaster grants. */
export function createChatWorkspaceService(
  store: ChatWorkspaceStore,
  access: TwitchChatAccess,
  source: ChatChannelSource,
  archive: ChatArchive,
  chat: Pick<TwitchChatService, "snapshot">,
) {
  return {
    async snapshot(account: TwitchAuthorizedAccount) {
      const allowed = access.channels(account.identity);
      if (!allowed.ok) return allowed;
      const current = store.read(account.identity.userId);
      if (!current.ok) return current;
      if (!current.value)
        return LedgerResult.error(
          "storage_unavailable",
          "Chat workspace could not be loaded. Refresh and retry.",
        );
      const unresolved = current.value.channels
        .filter((channel) => channel.login === null)
        .map((channel) => channel.userId);
      let channelNotice: string | null = null;
      const first = allowed.value[0];
      if (first) {
        const reader = chat.snapshot(account.identity, first);
        if (!reader.ok) channelNotice = reader.error.message;
      }
      if (unresolved.length) {
        const resolved = await source.resolve(account, { kind: "ids", values: unresolved });
        if (!resolved.ok) channelNotice ??= resolved.error.message;
        for (const channel of resolved.ok ? resolved.value : []) {
          const written = store.describe(account.identity.userId, channel);
          if (!written.ok) return written;
        }
      }
      const updated = store.read(account.identity.userId);
      const logging = archive.status(account.identity.userId);
      return updated.ok && updated.value
        ? LedgerResult.ok({
            ...updated.value,
            channelNotice,
            logging: logging.ok
              ? { kind: "ready" as const, status: logging.value }
              : { kind: "unavailable" as const, message: logging.error.message },
          })
        : updated.ok
          ? LedgerResult.error(
              "storage_unavailable",
              "Chat workspace is missing. Reload and retry.",
            )
          : updated;
    },
    async join(account: TwitchAuthorizedAccount, login: string) {
      const initialized = access.channels(account.identity);
      if (!initialized.ok) return initialized;
      const result = await source.resolve(account, { kind: "login", value: login });
      if (!result.ok) return result;
      const channel = result.value[0];
      if (!channel || result.value.length !== 1)
        return LedgerResult.error("not_found", "No Twitch channel matches that username.");
      const saved = store.watch(account.identity.userId, channel);
      if (!saved.ok) return saved;
      access.changed(account.identity.userId);
      return LedgerResult.ok(channel);
    },
    leave(account: TwitchAuthorizedAccount, channel: TwitchUserId) {
      const result = store.unwatch(account.identity.userId, channel);
      if (result.ok) access.changed(account.identity.userId);
      return result;
    },
    settings(
      account: TwitchAuthorizedAccount,
      expectedRevision: number,
      preferences: ChatPreferences,
    ) {
      return store.preferences(account.identity.userId, expectedRevision, preferences);
    },
    logs(account: TwitchAuthorizedAccount, query: ChatLogQuery) {
      return archive.search(account.identity.userId, query);
    },
    clearLogs(account: TwitchAuthorizedAccount) {
      return archive.clear(account.identity.userId);
    },
  };
}
export type ChatWorkspaceService = ReturnType<typeof createChatWorkspaceService>;

import type { TwitchIdentity as Identity, TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChatAccess } from "./chat-workspace";
import type { ChatArchive } from "./chat-archive";
import type {
  TwitchChatModerated,
  TwitchChatModeration,
  TwitchChatSnapshot,
  TwitchChatSource,
} from "./twitch-chat";
import { TwitchChat } from "./twitch-chat";
import type { TwitchOwnerAccounts } from "../auth/twitch-auth-service";
import { LedgerResult } from "../../ledger-result";

type ChannelBuffer = {
  snapshot: TwitchChatSnapshot;
  readonly seen: Set<string>;
  readonly sizes: Map<string, number>;
};
type Reader = {
  readonly channels: Map<TwitchUserId, ChannelBuffer>;
  readonly close: () => void;
  readonly update: (channels: readonly TwitchUserId[]) => void;
  identity: Identity;
};

function remember(buffer: ChannelBuffer, id: string): void {
  buffer.seen.add(id);
  while (buffer.seen.size > 1000) {
    const oldest = buffer.seen.values().next().value;
    if (oldest === undefined) break;
    buffer.seen.delete(oldest);
  }
}

/** Trims the reader's channels to `TwitchChat.maxReaderBytes`, oldest messages of the fullest channel first. */
function fitReader(channels: ReadonlyMap<TwitchUserId, ChannelBuffer>): void {
  let total = 0;
  for (const buffer of channels.values()) total += buffer.snapshot.retainedBytes;
  while (total > TwitchChat.maxReaderBytes) {
    let fullest: ChannelBuffer | undefined;
    for (const buffer of channels.values())
      if (!fullest || buffer.snapshot.retainedBytes > fullest.snapshot.retainedBytes)
        fullest = buffer;
    const oldest = fullest?.snapshot.messages[0];
    if (!fullest || !oldest) return;
    const size = fullest.sizes.get(oldest.id) ?? 0;
    fullest.sizes.delete(oldest.id);
    fullest.snapshot = {
      ...fullest.snapshot,
      messages: fullest.snapshot.messages.slice(1),
      retainedBytes: fullest.snapshot.retainedBytes - size,
      revision: fullest.snapshot.revision + 1,
    };
    total -= size;
  }
}

/**
 * What Twitch's deletions do to kept messages: `remove` drops them (the legacy dashboard), `keep` keeps them and
 * records each deletion, clear, timeout and ban beside the messages (`snapshot.moderation`, bounded), so a moderator's
 * view can still show what was removed. Saved logs are redacted either way.
 */
export type TwitchChatModerationMode = "remove" | "keep";

/** Appends a moderation entry, keeping the newest `TwitchChat.maxModeration`. */
function withLine(
  snapshot: TwitchChatSnapshot,
  line: TwitchChatModeration,
): readonly TwitchChatModeration[] {
  return [...(snapshot.moderation ?? []), line].slice(-TwitchChat.maxModeration);
}

/** How far apart two reports of one timeout or ban may be, in milliseconds. */
const sameAction = 10_000;

/**
 * Records a timeout or ban once when two readers report it: IRC's `CLEARCHAT` (no moderator) and `channel.moderate`
 * (with the moderator and reason). The fuller report replaces the anonymous one; a second anonymous one is dropped.
 */
function withModerated(
  snapshot: TwitchChatSnapshot,
  line: ModerationAction,
): readonly TwitchChatModeration[] | null {
  const lines = snapshot.moderation ?? [];
  const at = Date.parse(line.at);
  const same = lines
    .filter(isAction)
    .find(
      (known) =>
        known.kind === line.kind &&
        known.userId === line.userId &&
        Math.abs(Date.parse(known.at) - at) <= sameAction,
    );
  if (!same) return withLine(snapshot, line);
  if (line.moderator === "" || same.moderator !== "") return null;
  return withLine({ ...snapshot, moderation: lines.filter((known) => known !== same) }, line);
}
type ModerationAction = Extract<TwitchChatModeration, { kind: "timeout" | "ban" }>;
const isAction = (line: TwitchChatModeration): line is ModerationAction =>
  line.kind === "timeout" || line.kind === "ban";

/** Bounded per-account chat buffers isolate readers, retain deletion tombstones, and flag unrecoverable gaps. */
export function createTwitchChatService(
  auth: TwitchOwnerAccounts,
  source: TwitchChatSource,
  access: TwitchChatAccess,
  clock: { readonly now: () => string; readonly id: () => string },
  archive?: Pick<ChatArchive, "message" | "redact" | "gap">,
  mode: TwitchChatModerationMode = "remove",
) {
  const readers = new Map<TwitchUserId, Reader>();
  const remove = (userId: TwitchUserId) => {
    if (readers.has(userId)) archive?.gap(userId);
    readers.get(userId)?.close();
    readers.delete(userId);
  };
  const unsubscribe = auth.onRevoked(remove);
  const createBuffer = (id: TwitchUserId): ChannelBuffer => {
    const snapshot: TwitchChatSnapshot = {
      channelId: id,
      epoch: clock.id(),
      revision: 0,
      receivedCount: 0,
      retainedBytes: 0,
      state: "connecting",
      gaps: 0,
      messages: [],
    };
    if (mode === "keep") snapshot.moderation = [];
    return { snapshot, seen: new Set(), sizes: new Map() };
  };
  const service = {
    channels: access.channels,
    reconnect(identity: Identity) {
      remove(identity.userId);
    },
    snapshot(identity: Identity, channelId: TwitchUserId): LedgerResult<TwitchChatSnapshot> {
      const permitted = access.authorize(identity, channelId);
      if (!permitted.ok) return permitted;
      const monitored = access.channels(identity);
      if (!monitored.ok) return monitored;
      if (!identity.scopes.includes("user:read:chat"))
        return LedgerResult.error(
          "access_denied",
          "This Twitch identity cannot read the selected workspace channel. Reconnect with chat read permission or choose an authorized channel.",
        );
      let reader = readers.get(identity.userId);
      if (!reader) {
        const channels = new Map<TwitchUserId, ChannelBuffer>();
        for (const id of monitored.value) channels.set(id, createBuffer(id));
        let active = true;
        const connection = source.connect({
          userId: identity.userId,
          channels: [...channels.keys()],
          account: (force) => auth.account(identity.userId, force),
          onState: (id, state) => {
            if (!active) return;
            const buffer = channels.get(id);
            if (!buffer || buffer.snapshot.state === state) return;
            if (state === "gap" || state === "unavailable" || state === "revoked")
              archive?.gap(identity.userId);
            if (state === "revoked") buffer.sizes.clear();
            const next: TwitchChatSnapshot = {
              ...buffer.snapshot,
              state,
              messages: state === "revoked" ? [] : buffer.snapshot.messages,
              retainedBytes: state === "revoked" ? 0 : buffer.snapshot.retainedBytes,
              gaps: buffer.snapshot.gaps + (state === "gap" ? 1 : 0),
              revision: buffer.snapshot.revision + 1,
            };
            if (state === "revoked" && next.moderation) next.moderation = [];
            buffer.snapshot = next;
          },
          onEvent: (event) => {
            if (!active) return;
            const buffer = channels.get(
              event.kind === "message" ? event.message.channelId : event.channelId,
            );
            if (!buffer) return;
            if (event.kind === "moderated") {
              if (mode !== "keep") return;
              const moderation = withModerated(buffer.snapshot, {
                ...event.action,
                id: clock.id(),
                at: clock.now(),
              });
              if (moderation)
                buffer.snapshot = {
                  ...buffer.snapshot,
                  moderation: [...moderation],
                  revision: buffer.snapshot.revision + 1,
                };
              return;
            }
            let messages = buffer.snapshot.messages;
            let receivedCount = buffer.snapshot.receivedCount;
            let retainedBytes = buffer.snapshot.retainedBytes;
            if (event.kind === "message") {
              // Do not display new messages until the matching deletion/clear subscriptions are also live.
              if (buffer.snapshot.state !== "live") return;
              if (buffer.seen.has(event.message.id) || buffer.sizes.has(event.message.id)) return;
              remember(buffer, event.message.id);
              receivedCount++;
              const message = { ...event.message, receivedAt: clock.now() };
              const characters =
                message.text.length +
                message.parts.reduce(
                  (total, part) =>
                    total + part.text.length + (part.kind === "emote" ? part.id.length : 0),
                  0,
                );
              const size =
                characters > TwitchChat.maxMessageBytes
                  ? TwitchChat.maxMessageBytes + 1
                  : new TextEncoder().encode(JSON.stringify(message)).byteLength;
              if (size > TwitchChat.maxMessageBytes) {
                archive?.gap(identity.userId);
                buffer.snapshot = {
                  ...buffer.snapshot,
                  receivedCount,
                  revision: buffer.snapshot.revision + 1,
                  gaps: buffer.snapshot.gaps + 1,
                };
                return;
              }
              buffer.sizes.set(message.id, size);
              archive?.message(identity.userId, message);
              messages = [...messages, message];
              retainedBytes += size;
              while (
                messages.length > TwitchChat.maxMessages ||
                retainedBytes > TwitchChat.maxChannelBytes
              ) {
                const oldest = messages.shift();
                if (!oldest) break;
                retainedBytes -= buffer.sizes.get(oldest.id) ?? 0;
                buffer.sizes.delete(oldest.id);
              }
            } else if (mode === "keep") {
              if (event.kind === "delete") remember(buffer, event.messageId);
              archive?.redact(identity.userId, event);
              // A deletion of a message this reader never kept has nothing to mark.
              if (
                event.kind === "delete" &&
                !messages.some((message) => message.id === event.messageId)
              )
                return;
              const head = { id: clock.id(), at: clock.now() };
              const line: TwitchChatModeration =
                event.kind === "delete"
                  ? { ...head, kind: "delete", messageId: event.messageId }
                  : event.kind === "clear_user"
                    ? {
                        ...head,
                        kind: "clear_user",
                        userId: event.userId,
                        login: event.login,
                        name: event.name,
                      }
                    : { ...head, kind: "clear" };
              buffer.snapshot = {
                ...buffer.snapshot,
                moderation: [...withLine(buffer.snapshot, line)],
                revision: buffer.snapshot.revision + 1,
              };
              return;
            } else if (event.kind === "delete") {
              remember(buffer, event.messageId);
              messages = messages.filter((message) => message.id !== event.messageId);
            } else if (event.kind === "clear_user")
              messages = messages.filter((message) => message.userId !== event.userId);
            else messages = [];
            if (event.kind !== "message") {
              archive?.redact(identity.userId, event);
              const retained = new Set(messages.map((message) => message.id));
              for (const [id, size] of buffer.sizes)
                if (!retained.has(id)) {
                  retainedBytes -= size;
                  buffer.sizes.delete(id);
                }
            }
            buffer.snapshot = {
              ...buffer.snapshot,
              messages,
              receivedCount,
              retainedBytes,
              revision: buffer.snapshot.revision + 1,
            };
            if (event.kind === "message") fitReader(channels);
          },
        });
        reader = {
          channels,
          identity,
          update: connection.update,
          close: () => {
            active = false;
            connection.close();
          },
        };
        readers.set(identity.userId, reader);
      } else {
        reader.identity = identity;
        let changed = false;
        for (const id of reader.channels.keys())
          if (!monitored.value.includes(id)) {
            reader.channels.delete(id);
            changed = true;
          }
        for (const id of monitored.value)
          if (!reader.channels.has(id)) {
            reader.channels.set(id, createBuffer(id));
            changed = true;
          }
        if (changed) reader.update(monitored.value);
      }
      const channel = reader.channels.get(channelId);
      return channel
        ? LedgerResult.ok(channel.snapshot)
        : LedgerResult.error(
            "access_denied",
            "This channel is not available to the current Twitch reader.",
          );
    },
    /**
     * Records what a moderator did in `channelId` (a timeout or ban, from `channel.moderate` where `actor` moderates)
     * beside the chat `actor` reads; nothing happens for a channel the reader does not keep or in `remove` mode.
     */
    moderated(actor: TwitchUserId, channelId: TwitchUserId, moderated: TwitchChatModerated) {
      const buffer = readers.get(actor)?.channels.get(channelId);
      if (!buffer || mode !== "keep") return;
      const moderation = withModerated(buffer.snapshot, {
        ...moderated,
        id: clock.id(),
        at: clock.now(),
      });
      if (!moderation) return;
      buffer.snapshot = {
        ...buffer.snapshot,
        moderation: [...moderation],
        revision: buffer.snapshot.revision + 1,
      };
    },
    close() {
      unsubscribe();
      unwatch();
      for (const userId of readers.keys()) remove(userId);
    },
  };
  const unwatch = access.onChange((actor) => {
    const reader = readers.get(actor);
    if (!reader) return;
    const channels = access.channels(reader.identity);
    const first = channels.ok ? channels.value[0] : undefined;
    if (!first) {
      remove(actor);
      return;
    }
    const result = service.snapshot(reader.identity, first);
    if (!result.ok) remove(actor);
  });
  return service;
}

/** Snapshot reads are authenticated by the HTTP layer; no public or overlay route receives chat. */
export type TwitchChatService = ReturnType<typeof createTwitchChatService>;

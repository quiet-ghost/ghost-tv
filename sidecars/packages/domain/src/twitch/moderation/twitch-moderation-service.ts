import { LedgerResult } from "../../ledger-result";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChatAccess } from "../chat/chat-workspace";
import type { TwitchOwnerAccounts } from "../auth/twitch-auth-service";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { TwitchModeration } from "./twitch-moderation";
import type {
  TwitchModerationCommand,
  TwitchModerationSnapshot,
  TwitchModerationSource,
  TwitchModerationEventSource,
  TwitchPrivateFeature,
  TwitchPrivateSnapshot,
} from "./twitch-moderation";

type PrivateChannel = {
  readonly features: readonly TwitchPrivateFeature[];
  readonly permissions: string;
  snapshot: TwitchPrivateSnapshot;
  readonly settled: Set<string>;
};
type PrivateReader = {
  identity: TwitchAuthorizedAccount["identity"];
  readonly channels: Map<TwitchUserId, PrivateChannel>;
  connection: { close(): void } | null;
  generation: number;
};
type Resources = Pick<
  Extract<TwitchModerationSnapshot, { kind: "moderator" }>,
  "settings" | "pinned" | "shield"
>;
const empty = (features: readonly TwitchPrivateFeature[]): TwitchPrivateSnapshot => ({
  streams: features.map((feature) => ({ feature, state: "connecting", gaps: 0 })),
  held: [],
  suspicious: [],
  activity: [],
});

function markSettled(buffer: PrivateChannel, id: string): void {
  buffer.settled.add(id);
  while (buffer.settled.size > 1000) {
    const first = buffer.settled.values().next().value;
    if (first === undefined) break;
    buffer.settled.delete(first);
  }
  buffer.snapshot = {
    ...buffer.snapshot,
    held: buffer.snapshot.held.filter((entry) => entry.id !== id),
  };
}

/** Private snapshots require a fresh actual-role check on every read, independently of pool-management permissions. */
export function createTwitchModerationService(dependencies: {
  readonly auth: TwitchOwnerAccounts;
  readonly source: TwitchModerationSource;
  readonly events: TwitchModerationEventSource;
  readonly access: TwitchChatAccess;
  readonly now: () => number;
}) {
  const { auth, source, events, access, now } = dependencies;
  const readers = new Map<TwitchUserId, PrivateReader>();
  const resources = new Map<
    string,
    { expiresAt: number; value: Resources; buffer: PrivateChannel }
  >();
  const resourceLoads = new Map<
    string,
    { promise: Promise<Resources>; buffer: PrivateChannel; version: number }
  >();
  const resourceVersions = new Map<string, number>();
  const invalidate = (key: string) => {
    resources.delete(key);
    resourceVersions.set(key, (resourceVersions.get(key) ?? 0) + 1);
  };
  const rebuild = (actor: TwitchUserId, reader: PrivateReader) => {
    reader.connection?.close();
    reader.generation++;
    const generation = reader.generation;
    if (reader.channels.size === 0) {
      reader.connection = null;
      return;
    }
    for (const buffer of reader.channels.values())
      buffer.snapshot = {
        ...empty(buffer.features),
        streams: buffer.snapshot.streams.map((stream) => ({
          ...stream,
          state: "connecting",
          gaps: stream.gaps + (generation > 1 ? 1 : 0),
        })),
      };
    reader.connection = events.connect({
      userId: actor,
      channels: [...reader.channels].map(([channelId, buffer]) => ({
        channelId,
        features: buffer.features,
      })),
      account: (force) => auth.account(actor, force),
      onState(channel, feature, state) {
        if (reader.generation !== generation) return;
        const buffer = reader.channels.get(channel);
        if (!buffer) return;
        buffer.snapshot = {
          ...buffer.snapshot,
          streams: buffer.snapshot.streams.map((entry) =>
            entry.feature === feature
              ? {
                  ...entry,
                  state,
                  gaps:
                    entry.gaps +
                    ((state === "gap" || state === "unavailable") && entry.state !== state ? 1 : 0),
                }
              : entry,
          ),
          held: state !== "live" && feature === "automod" ? [] : buffer.snapshot.held,
          suspicious:
            state !== "live" && feature === "suspicious" ? [] : buffer.snapshot.suspicious,
          activity: state !== "live" && feature === "activity" ? [] : buffer.snapshot.activity,
        };
      },
      onEvent(event) {
        if (reader.generation !== generation) return;
        const buffer = reader.channels.get(event.channelId);
        const feature =
          event.kind === "hold" || event.kind === "resolve"
            ? "automod"
            : event.kind === "activity"
              ? "activity"
              : "suspicious";
        if (
          !buffer ||
          !buffer.snapshot.streams.some(
            (entry) => entry.feature === feature && entry.state === "live",
          )
        )
          return;
        const snapshot = buffer.snapshot;
        if (event.kind === "resolve") {
          markSettled(buffer, event.messageId);
          return;
        }
        if (event.kind === "hold") {
          if (buffer.settled.has(event.message.id)) return;
          const held = [
            ...snapshot.held.filter((entry) => entry.id !== event.message.id),
            event.message,
          ];
          buffer.snapshot = {
            ...snapshot,
            held: held.slice(-100),
            streams:
              held.length > 100
                ? snapshot.streams.map((entry) =>
                    entry.feature === "automod" ? { ...entry, gaps: entry.gaps + 1 } : entry,
                  )
                : snapshot.streams,
          };
        } else if (event.kind === "suspicious")
          buffer.snapshot = {
            ...snapshot,
            suspicious: [
              ...snapshot.suspicious.filter((entry) => entry.id !== event.message.id),
              event.message,
            ].slice(-100),
          };
        else if (event.kind === "treatment")
          buffer.snapshot = {
            ...snapshot,
            suspicious:
              event.status === "none" || event.status === "no_treatment"
                ? snapshot.suspicious.filter((entry) => entry.userId !== event.userId)
                : snapshot.suspicious.map((entry) =>
                    entry.userId === event.userId ? { ...entry, status: event.status } : entry,
                  ),
          };
        else
          buffer.snapshot = {
            ...snapshot,
            activity: [
              ...snapshot.activity.filter((entry) => entry.id !== event.event.id),
              event.event,
            ].slice(-100),
          };
      },
    });
  };
  const clearChannel = (actor: TwitchUserId, channel: TwitchUserId) => {
    invalidate(`${actor}:${channel}`);
    const reader = readers.get(actor);
    if (reader?.channels.delete(channel)) rebuild(actor, reader);
    resourceVersions.delete(`${actor}:${channel}`);
  };
  const unsubscribe = auth.onRevoked((actor) => {
    const reader = readers.get(actor);
    if (reader) {
      reader.generation++;
      reader.connection?.close();
      reader.channels.clear();
      readers.delete(actor);
    }
    for (const key of resources.keys()) if (key.startsWith(`${actor}:`)) resources.delete(key);
    for (const key of resourceVersions.keys())
      if (key.startsWith(`${actor}:`)) resourceVersions.delete(key);
    for (const key of resourceLoads.keys())
      if (key.startsWith(`${actor}:`)) resourceLoads.delete(key);
  });
  const unwatch = access.onChange((actor) => {
    const reader = readers.get(actor);
    if (!reader) return;
    const channels = access.channels(reader.identity);
    let changed = false;
    for (const channel of reader.channels.keys())
      if (!channels.ok || !channels.value.includes(channel)) {
        changed = true;
        reader.channels.delete(channel);
        resources.delete(`${actor}:${channel}`);
        resourceVersions.delete(`${actor}:${channel}`);
        resourceLoads.delete(`${actor}:${channel}`);
      }
    if (changed) rebuild(actor, reader);
  });
  const ensure = (account: TwitchAuthorizedAccount, channel: TwitchUserId) => {
    let reader = readers.get(account.identity.userId);
    if (!reader) {
      reader = { channels: new Map(), connection: null, generation: 0, identity: account.identity };
      readers.set(account.identity.userId, reader);
    }
    reader.identity = account.identity;
    const features = TwitchModeration.features(account.identity.scopes);
    const permissions = account.identity.scopes.toSorted().join(" ");
    const existing = reader.channels.get(channel);
    if (!existing || existing.permissions !== permissions) {
      resources.delete(`${account.identity.userId}:${channel}`);
      reader.channels.set(channel, {
        features,
        permissions,
        snapshot: empty(features),
        settled: new Set(),
      });
      rebuild(account.identity.userId, reader);
    }
    return reader.channels.get(channel);
  };
  const role = async (account: TwitchAuthorizedAccount, channel: TwitchUserId) => {
    const permitted = access.authorize(account.identity, channel);
    if (!permitted.ok) {
      clearChannel(account.identity.userId, channel);
      return permitted;
    }
    const result = await source.role(account, channel);
    const current = access.authorize(account.identity, channel);
    if (!current.ok) {
      clearChannel(account.identity.userId, channel);
      return current;
    }
    if (!result.ok || result.value === "viewer") clearChannel(account.identity.userId, channel);
    return result;
  };
  const loadResources = (
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    buffer: PrivateChannel,
  ): Promise<Resources> => {
    const key = `${account.identity.userId}:${channel}`;
    const version = resourceVersions.get(key) ?? 0;
    const pending = resourceLoads.get(key);
    if (pending?.buffer === buffer && pending.version === version) return pending.promise;
    const cached = resources.get(key);
    if (cached?.buffer === buffer && cached.expiresAt > now()) return Promise.resolve(cached.value);
    const task = Promise.all([
      source.settings(account, channel),
      source.pinned(account, channel),
      source.shield(account, channel),
    ])
      .then(([settings, pinned, shield]): Resources => {
        const value: Resources = {
          settings: settings.ok
            ? { kind: "ready", value: settings.value }
            : { kind: "unavailable", message: settings.error.message },
          pinned: pinned.ok
            ? { kind: "ready", value: pinned.value }
            : { kind: "unavailable", message: pinned.error.message },
          shield: shield.ok
            ? { kind: "ready", value: shield.value }
            : { kind: "unavailable", message: shield.error.message },
        };
        if (
          readers.get(account.identity.userId)?.channels.get(channel) === buffer &&
          (resourceVersions.get(key) ?? 0) === version
        )
          resources.set(key, { value, buffer, expiresAt: now() + 15_000 });
        return value;
      })
      .finally(() => {
        if (resourceLoads.get(key)?.promise === task) resourceLoads.delete(key);
      });
    resourceLoads.set(key, { promise: task, buffer, version });
    return task;
  };
  return {
    async snapshot(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
    ): Promise<LedgerResult<TwitchModerationSnapshot>> {
      const verified = await role(account, channel);
      if (!verified.ok) return verified;
      if (verified.value === "viewer")
        return LedgerResult.ok({
          kind: "viewer",
          actorId: account.identity.userId,
          channelId: channel,
        });
      const buffer = ensure(account, channel);
      if (!buffer)
        return LedgerResult.error(
          "request_failed",
          "The private moderation reader could not start. Retry the moderation panel.",
        );
      const values = await loadResources(account, channel, buffer);
      // Authorization can change while REST reads are in flight; do not return detached private buffers.
      if (readers.get(account.identity.userId)?.channels.get(channel) !== buffer)
        return LedgerResult.error(
          "access_denied",
          "Moderation access changed while loading. Reopen the panel after verifying your Twitch role.",
        );
      return LedgerResult.ok({
        kind: "moderator",
        actorId: account.identity.userId,
        channelId: channel,
        role: verified.value,
        actions: TwitchModeration.actions(account.identity.scopes, verified.value),
        readable: TwitchModeration.readable(account.identity.scopes),
        missingScopes: TwitchModeration.requestedScopes.filter(
          (scope) => !account.identity.scopes.includes(scope),
        ),
        ...values,
        feed: buffer.snapshot,
      });
    },
    async act(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
      command: TwitchModerationCommand,
    ): Promise<LedgerResult<void>> {
      const verified = await role(account, channel);
      if (!verified.ok) return verified;
      if (verified.value === "viewer")
        return LedgerResult.error(
          "access_denied",
          "Pool management does not grant Twitch moderation. This account is not a moderator or broadcaster in the selected channel.",
        );
      if (verified.value !== "broadcaster" && TwitchModeration.broadcasterOnly(command.kind))
        return LedgerResult.error(
          "access_denied",
          "Only the broadcaster can change moderators, VIPs, raids and stream markers. No action was sent.",
        );
      if (!account.identity.scopes.includes(TwitchModeration.scope(command.kind)))
        return LedgerResult.error(
          "access_denied",
          `Reconnect your own Twitch account with ${TwitchModeration.scope(command.kind)} permission.`,
        );
      if (command.kind === "automod") {
        const held = readers.get(account.identity.userId)?.channels.get(channel)?.snapshot;
        if (
          !held?.streams.some((entry) => entry.feature === "automod" && entry.state === "live") ||
          !held.held.some((message) => message.id === command.messageId)
        )
          return LedgerResult.error(
            "access_denied",
            "This held message was not observed in your authorized AutoMod feed for this channel. Refresh the queue; no decision was sent.",
          );
      }
      const result = await source.act(account, channel, command);
      invalidate(`${account.identity.userId}:${channel}`);
      if (!result.ok && result.error.code === "access_denied") await role(account, channel);
      if (result.ok && command.kind === "automod") {
        const buffer = readers.get(account.identity.userId)?.channels.get(channel);
        if (buffer) markSettled(buffer, command.messageId);
      }
      return result;
    },
    async unbanRequests(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
      cursor: string | null,
    ) {
      const verified = await role(account, channel);
      if (!verified.ok) return verified;
      return verified.value === "viewer"
        ? LedgerResult.error<never>(
            "access_denied",
            "Unban requests are visible only to the channel's current moderators and broadcaster.",
          )
        : source.unbanRequests(account, channel, cursor);
    },
    async reconnect(account: TwitchAuthorizedAccount, channel: TwitchUserId) {
      const verified = await role(account, channel);
      if (!verified.ok) return verified;
      if (verified.value === "viewer")
        return LedgerResult.error<never>(
          "access_denied",
          "Only current channel moderators and the broadcaster can connect private feeds.",
        );
      const previous = readers.get(account.identity.userId)?.channels.get(channel);
      const buffer = ensure(account, channel);
      const reader = readers.get(account.identity.userId);
      if (reader && buffer === previous) rebuild(account.identity.userId, reader);
      invalidate(`${account.identity.userId}:${channel}`);
      return LedgerResult.ok(undefined);
    },
    close() {
      unsubscribe();
      unwatch();
      for (const reader of readers.values()) {
        reader.generation++;
        reader.connection?.close();
        reader.channels.clear();
      }
      readers.clear();
      resources.clear();
    },
  };
}
export type TwitchModerationService = ReturnType<typeof createTwitchModerationService>;

import type { GameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import type { GameCatalogStore } from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { HostChannelRoles } from "@ghost-stream/domain/host/host-channel-roles.ts";
import type { HostMemberStore } from "@ghost-stream/domain/host/host-members.ts";
import type { HostOwnerStore } from "@ghost-stream/domain/host/host-owner.ts";
import type { HostOwnerToken } from "@ghost-stream/domain/host/host-owner-token.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchOwnerAccounts } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import type {
  TwitchIdentity,
  TwitchRoster,
} from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createGameCallCollector } from "@ghost-stream/domain/twitch/calls/game-call-collector.ts";
import { createGameCallMatcher } from "@ghost-stream/domain/twitch/calls/game-call-matcher.ts";
import { createGameCallService } from "@ghost-stream/domain/twitch/calls/game-call-service.ts";
import type { GameCallService } from "@ghost-stream/domain/twitch/calls/game-call-service.ts";
import type { GameCallStore } from "@ghost-stream/domain/twitch/calls/game-call-store.ts";
import { twitchEventTimeSchema } from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import { createSharedTwitchChannelSource } from "@ghost-stream/domain/twitch/events/shared-twitch-channel-source.ts";
import { createGiveawayCollector } from "@ghost-stream/domain/twitch/giveaways/giveaway-collector.ts";
import { createGiveawayService } from "@ghost-stream/domain/twitch/giveaways/giveaway-service.ts";
import type {
  GiveawayActor,
  GiveawayService,
} from "@ghost-stream/domain/twitch/giveaways/giveaway-service.ts";
import type { GiveawayStore } from "@ghost-stream/domain/twitch/giveaways/giveaway-store.ts";
import { readGamePickerRandom } from "../adapters/catalog/game-picker-random";
import { createTwitchChannelSource } from "../adapters/twitch/events/twitch-channel-source";
import { EventSubSessions } from "../adapters/twitch/eventsub/eventsub-session";
import { createOwnerEventSub } from "./owner-eventsub";
import type { OwnerEventSub } from "./owner-eventsub";
import { createTwitchGiveawaySource } from "../adapters/twitch/giveaways/twitch-giveaway-source";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { createOwnerChatAccess, ownerChatChannels } from "@ghost-stream/domain/host/owner-chat.ts";
import type { OwnerChatChannel } from "@ghost-stream/domain/host/owner-chat.ts";
import type { HostWorkspaceStore } from "@ghost-stream/domain/host/host-workspaces.ts";
import { createTwitchChatService } from "@ghost-stream/domain/twitch/chat/twitch-chat-service.ts";
import type {
  TwitchChatMessage,
  TwitchChatSnapshot,
  TwitchChatSource,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type {
  TwitchSendInput,
  TwitchSendResult,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createTwitchEventSubSource } from "../adapters/twitch/chat/twitch-eventsub";
import { createIrcChatSource } from "../adapters/twitch/chat/irc/irc-chat-source";
import {
  createIrcWebSocketTransport,
  systemIrcTimers,
} from "../adapters/twitch/chat/irc/irc-websocket";
import { createHybridChatSource } from "@ghost-stream/domain/twitch/chat/hybrid-chat-source.ts";
import type { ChatReaderLayout } from "@ghost-stream/domain/twitch/chat/chat-reader-plan.ts";
import { createTwitchChatSender } from "../adapters/twitch/chat/twitch-chat-sender";
import type { TwitchChatSender } from "../adapters/twitch/chat/twitch-chat-sender";
import { createTwitchModerationService } from "@ghost-stream/domain/twitch/moderation/twitch-moderation-service.ts";
import type {
  TwitchModerationCommand,
  TwitchModerationEventSource,
  TwitchModerationSnapshot,
  TwitchModerationSource,
  TwitchUnbanPage,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import { createTwitchModerationSource } from "../adapters/twitch/moderation/twitch-moderation";
import { createTwitchModerationEvents } from "../adapters/twitch/moderation/twitch-moderation-events";
import { createTwitchBadgeSource } from "../adapters/twitch/chat/twitch-chat-badges";
import { createTwitchBadgeService } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import type {
  TwitchBadgeCatalogue,
  TwitchBadgeSource,
} from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import { chatWorkspaceLimits } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { ChatWorkspaceStore } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { ChatChannelSource } from "@ghost-stream/domain/twitch/chat/chat-workspace-service.ts";
import type { ChatChannel } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { createChatArchive } from "@ghost-stream/domain/twitch/chat/chat-archive.ts";
import type { ChatArchive } from "@ghost-stream/domain/twitch/chat/chat-archive.ts";
import type { TwitchStreamSessionLog } from "@ghost-stream/domain/twitch/stream/twitch-stream-session.ts";
import type {
  ChatHistoryPage,
  ChatHistoryQuery,
  ChatHistoryRecent,
  ChatLogPage,
  ChatLogQuery,
  ChatLogStatus,
  ChatLogStore,
} from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import { createRecentMessagesSource } from "../adapters/twitch/chat/recent-messages";
import type { RecentMessagesSource } from "../adapters/twitch/chat/recent-messages";
import type {
  ChatLogging,
  ChatPreferences,
  ChatPreferencesRecord,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { OwnerChatMonitored } from "@ghost-stream/domain/host/owner-chat.ts";
import { createTwitchChatChannels } from "../adapters/twitch/chat/twitch-chat-channels";
import { createChatHeader } from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import type {
  ChatHeaderSource,
  OwnerChatModes,
  OwnerChatStatus,
  OwnerChattersPage,
} from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import { createTwitchChatHeaderSource } from "../adapters/twitch/chat/twitch-chat-header";
import { createTwitchUserCardSource } from "../adapters/twitch/chat/twitch-user-card";
import { createTwitchUserCardService } from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";
import type {
  TwitchUserCard,
  TwitchUserCardSource,
} from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";
import { createChatEmoteSource } from "../adapters/twitch/chat/chat-emotes";
import { createChatEmoteService } from "@ghost-stream/domain/twitch/chat/chat-emote-service.ts";
import type { ChatEmoteSource } from "@ghost-stream/domain/twitch/chat/chat-emotes.ts";
import { OwnerChatEmotes } from "@ghost-stream/domain/twitch/chat/owner-chat-emotes.ts";
import type { OwnerChatEmoteSet } from "@ghost-stream/domain/twitch/chat/owner-chat-emotes.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";

/** Streams accept a role this old; commands always ask Twitch. */
export const streamRoleFreshnessMs = 60_000;

/**
 * Giveaways and game calls on the standalone host, collected with the owner's Device Code grant and the public client
 * (Helix requires the token's own client ID). Actors are the listener's ledger actor: the owner, or a member verified
 * at pairing. The host holds no member token, so a member's moderator role is read with the owner's token.
 */
export type OwnerTwitchRuntime = {
  readonly giveaways: GiveawayService;
  readonly calls: GameCallService;
  /** The actor as a Twitch identity built from the owner/member records; it carries no token scopes. */
  identity(actor: LedgerActor): LedgerResult<TwitchIdentity>;
  /** `freshnessMs` bounds how old a member's cached moderator role may be (0 for commands). */
  giveawayActor(actor: LedgerActor, freshnessMs: number): LedgerResult<GiveawayActor>;
  /**
   * Cheap per-domain change markers for the owner's channel. Giveaway entrants do not bump the pool revision, so the
   * giveaway marker covers the first snapshot page and collector state.
   */
  fingerprints(): { readonly giveaways: string; readonly calls: string };
  /**
   * Chat sent with this device owner's own token and read with it over EventSub (their channel, the workspaces they
   * joined, the earliest-added channels within the budget), the other added channels over anonymous IRC.
   */
  readonly chat: OwnerChat;
  /** Moderation with the owner's own token and real Twitch role, in the same channels as chat. */
  readonly moderation: OwnerModeration;
  /**
   * The owner signed out: chat readers (EventSub and IRC), moderation feeds and giveaway/call collection stop, as when
   * Twitch revokes a grant, so nothing keeps using the forgotten token. Saved logs record the gap.
   */
  signedOut(owner: TwitchUserId): void;
  /** The owner signed in again: collection and saved-log capture resume where they were left. */
  signedIn(): Promise<void>;
  close(): Promise<void>;
};

export type OwnerModeration = {
  snapshot(channel: TwitchUserId): Promise<LedgerResult<TwitchModerationSnapshot>>;
  act(channel: TwitchUserId, command: TwitchModerationCommand): Promise<LedgerResult<void>>;
  unbanRequests(
    channel: TwitchUserId,
    cursor: string | null,
  ): Promise<LedgerResult<TwitchUnbanPage>>;
  reconnect(channel: TwitchUserId): Promise<LedgerResult<void>>;
};

/** How a channel's recent-chat reads went: read at a time, or failed once or twice. */
type RecentRead =
  | { readonly kind: "read"; readonly at: number }
  | { readonly kind: "failed"; readonly tries: 1 | 2; readonly at: number };
const RecentRead = {
  /** A read is reused for ten minutes; a failure is tried once more after a minute, then not again. */
  due(last: RecentRead, at: number): boolean {
    if (last.kind === "read") return at - last.at >= 10 * 60_000;
    return last.tries === 1 && at - last.at >= 60_000;
  },
  after(last: RecentRead | undefined, ok: boolean, at: number): RecentRead {
    if (ok) return { kind: "read", at };
    return { kind: "failed", tries: last?.kind === "failed" ? 2 : 1, at };
  },
} as const;

/** Which saved messages a delete removes. */
export type OwnerChatLogScope =
  | { readonly kind: "all" }
  | { readonly kind: "channel"; readonly channelId: TwitchUserId };

export type OwnerChat = {
  channels(): LedgerResult<readonly OwnerChatChannel[]>;
  /** The channels the owner added by login, saved for this owner; the reader follows them too. */
  monitored(): LedgerResult<OwnerChatMonitored>;
  /** Adds a channel by Twitch login, resolved with the owner's token. */
  monitor(login: string): Promise<LedgerResult<OwnerChatMonitored>>;
  unmonitor(channel: TwitchUserId): LedgerResult<OwnerChatMonitored>;
  /** Saves a new order of the added channels; `order` names each of them once. */
  reorder(order: readonly TwitchUserId[]): LedgerResult<OwnerChatMonitored>;
  /** Every chat channel's avatar and live broadcast, shared for 30 seconds. */
  status(): Promise<LedgerResult<OwnerChatStatus>>;
  /** A chat channel's public chat modes. */
  modes(channel: TwitchUserId): Promise<LedgerResult<OwnerChatModes>>;
  /** A page of a chat channel's chatters, which Twitch lists only to its broadcaster and moderators. */
  chatters(channel: TwitchUserId, cursor: string | null): Promise<LedgerResult<OwnerChattersPage>>;
  /** A Twitch user by login, read with the owner's token, for chat commands and the user card. */
  user(login: string): Promise<LedgerResult<ChatChannel>>;
  /**
   * The user card for `userId` in a channel this device reads: profile and relationship to the channel, each part read
   * with the owner's own token and role. Reads are reused for 30 seconds unless `fresh`.
   */
  card(
    channel: TwitchUserId,
    userId: TwitchUserId,
    fresh: boolean,
  ): Promise<LedgerResult<TwitchUserCard>>;
  /**
   * Saved chat logs on this computer: opt-in, held to the owner's size limit, kept 1/7/30/90 days or until the limit
   * trims them, for every channel read or only chosen ones.
   */
  logStatus(): LedgerResult<ChatLogStatus>;
  setLogging(policy: ChatLogging): LedgerResult<ChatLogStatus>;
  /** The owner's saved chat customization (display, highlights, ignores), with its revision. */
  preferences(): LedgerResult<ChatPreferencesRecord>;
  /** Replaces it when `expectedRevision` is still current; the logging policy keeps its own route and stays as saved. */
  savePreferences(
    expectedRevision: number,
    preferences: ChatPreferences,
  ): LedgerResult<ChatPreferencesRecord>;
  logs(query: ChatLogQuery): LedgerResult<ChatLogPage>;
  /**
   * A channel's earlier messages before the oldest the client shows, from saved logs; when those run out, recent chat
   * from recent-messages.robotty.de fills in (the chat setting `recentMessages`), read at most once per channel every
   * ten minutes and, after a failure, tried once more a minute later at the earliest.
   */
  history(channel: TwitchUserId, query: ChatHistoryQuery): Promise<LedgerResult<ChatHistoryPage>>;
  clearLogs(scope: OwnerChatLogScope): LedgerResult<ChatLogStatus>;
  snapshot(channel: TwitchUserId): LedgerResult<TwitchChatSnapshot>;
  send(input: TwitchSendInput): Promise<LedgerResult<TwitchSendResult>>;
  /** Badge art for a channel this device reads: its own versions over the global ones, cached for an hour. */
  badges(channel: TwitchUserId): Promise<LedgerResult<TwitchBadgeCatalogue>>;
  /**
   * The channel's 7TV, BTTV and FFZ sets (shared public caches, five minutes) and the owner's own Twitch emotes
   * (`user:read:emotes`), labelled by the channel each belongs to. A failed provider is named, never fatal.
   */
  emotes(channel: TwitchUserId): Promise<LedgerResult<OwnerChatEmoteSet>>;
};

/** Channel names kept for labelling owned emotes; names rarely change, so they stay for the runtime's life. */
const emoteOwnerNames = 500;
/** Helix user lookups take at most this many IDs (Get Users' most, the channel adapter's bound). */
const emoteOwnerBatch = 100;

const notPaired = () =>
  LedgerResult.error<never>(
    "access_denied",
    "This member is no longer paired with this host. Ask the owner for a new invite.",
  );

export async function createOwnerTwitchRuntime(input: {
  readonly clientId: string;
  readonly token: HostOwnerToken;
  readonly roles: HostChannelRoles;
  readonly roster: TwitchRoster;
  readonly hostOwner: HostOwnerStore;
  readonly hostMembers: HostMemberStore;
  readonly giveawayStore: GiveawayStore;
  readonly callStore: GameCallStore;
  readonly catalogStore: GameCatalogStore;
  readonly catalog: GameCatalogService;
  readonly hostWorkspaces: HostWorkspaceStore;
  /** The owner's added channels and logging policy, kept under their Twitch user ID. */
  readonly chatWorkspaceStore: ChatWorkspaceStore;
  readonly chatLogStore: ChatLogStore;
  readonly now: () => Date;
  /**
   * The owner's shared EventSub session (also the stream manager's): collection and moderation feeds attach to it, and
   * the chat reader's session is counted with it. Without one the runtime makes its own.
   */
  readonly eventSub?: OwnerEventSub;
  /**
   * The stream manager's broadcast figures: the chat reader counts the owner's own channel's messages and chatters into
   * it (user IDs only, never text), and starts when a broadcast begins so the counts do not wait for an open chat view.
   */
  readonly streamSession?: TwitchStreamSessionLog;
  /** Tests replace Twitch's EventSub readers, the IRC reader and Helix calls. */
  readonly chatSource?: TwitchChatSource;
  /** Reads added channels past the chat socket's EventSub budget; by default anonymous Twitch IRC. */
  readonly ircSource?: TwitchChatSource;
  readonly moderationSource?: TwitchModerationSource;
  readonly moderationEvents?: TwitchModerationEventSource;
  readonly chatSender?: Pick<TwitchChatSender, "send">;
  readonly badgeSource?: TwitchBadgeSource;
  readonly emoteSource?: ChatEmoteSource;
  readonly channelSource?: ChatChannelSource;
  readonly headerSource?: ChatHeaderSource;
  readonly userCardSource?: TwitchUserCardSource;
  /** recent-messages.robotty.de by default; tests replace it and never contact it. */
  readonly recentMessages?: RecentMessagesSource;
}): Promise<OwnerTwitchRuntime> {
  const { token, roster, now } = input;
  const revokedListeners = new Set<(userId: TwitchUserId) => void>();
  const accounts: TwitchOwnerAccounts = {
    async account(userId, force) {
      const owner = token.ownerId();
      if (!owner.ok) return owner;
      if (owner.value !== userId)
        return LedgerResult.error(
          "access_denied",
          "Only the install owner's channel is collected on this host. No other account's token is held.",
        );
      return token.account(force);
    },
    // Signing out forgets the grant in place; signing in again replaces it.
    onRevoked(notify) {
      revokedListeners.add(notify);
      return () => {
        revokedListeners.delete(notify);
      };
    },
  };
  const clock = () => twitchEventTimeSchema.parse(now().toISOString());
  const eventSub = input.eventSub ?? createOwnerEventSub(input.clientId, fetch);
  const shared = EventSubSessions.shared(eventSub.session);
  // Giveaways and calls share one collection consumer, which shares the owner's session with the other features.
  const ownerEvents = createSharedTwitchChannelSource(createTwitchChannelSource(shared));
  const giveawayCollector = createGiveawayCollector({
    store: input.giveawayStore,
    auth: accounts,
    source: ownerEvents,
    roster,
    now: clock,
  });
  const matcher = createGameCallMatcher(input.catalogStore);
  const callCollector = createGameCallCollector({
    store: input.callStore,
    matcher,
    auth: accounts,
    source: ownerEvents,
    reservedMessage: giveawayCollector.reservedMessage,
    roster,
    now: clock,
  });
  // A refresh changes the pool's catalogue size without a pool revision, so the calls fingerprint counts refreshes.
  let catalogRefreshes = 0;
  const catalog: GameCatalogService = {
    ...input.catalog,
    async refresh() {
      const refreshed = await input.catalog.refresh();
      if (refreshed.ok) catalogRefreshes += 1;
      return refreshed;
    },
  };
  const calls = createGameCallService({
    store: input.callStore,
    matcher,
    collector: callCollector,
    catalog,
    roster,
    now: clock,
    id: () => crypto.randomUUID(),
    random: readGamePickerRandom,
  });
  const giveaways = createGiveawayService({
    store: input.giveawayStore,
    collector: giveawayCollector,
    auth: accounts,
    source: createTwitchGiveawaySource(fetch, input.clientId, () => now().getTime()),
    roster,
    now: clock,
    id: () => crypto.randomUUID(),
    random: readGamePickerRandom,
  });

  const resumedCalls = await callCollector.resume("restart");
  if (!resumedCalls.ok)
    console.error("game_call_startup_resume_failure", { code: resumedCalls.error.code });
  const announcements = input.giveawayStore.recoverAnnouncements();
  if (!announcements.ok)
    console.error("giveaway_announcement_recovery_failure", { code: announcements.error.code });
  const resumedGiveaways = await giveawayCollector.resume("restart");
  if (!resumedGiveaways.ok)
    console.error("giveaway_startup_resume_failure", { code: resumedGiveaways.error.code });

  const identity = (actor: LedgerActor): LedgerResult<TwitchIdentity> => {
    if (actor.role === "owner") {
      const owner = input.hostOwner.read();
      if (!owner.ok) return owner;
      if (!owner.value)
        return LedgerResult.error(
          "access_denied",
          "Sign in with Twitch as this install's owner before using giveaways or calls.",
        );
      return LedgerResult.ok({
        userId: owner.value.userId,
        login: owner.value.login,
        scopes: [],
        expiresInSeconds: 0,
        actor,
      });
    }
    const member = input.hostMembers.read(actor.userId);
    if (!member.ok) return member;
    if (!member.value) return notPaired();
    return LedgerResult.ok({
      userId: member.value.userId,
      login: member.value.login,
      scopes: [],
      expiresInSeconds: 0,
      actor,
    });
  };

  const workspaceStore = input.chatWorkspaceStore;
  const chatChannels = () =>
    ownerChatChannels(input.hostOwner, input.hostWorkspaces, workspaceStore);
  const chatAccess = createOwnerChatAccess(chatChannels);
  // Saved logs record every channel the owner reads, and only while that owner is this install's owner.
  const archive = createChatArchive(
    input.chatLogStore,
    workspaceStore,
    () => now().toISOString(),
    (actor) => {
      const channels = chatChannels();
      if (!channels.ok) return channels;
      return LedgerResult.ok(
        channels.value[0]?.userId === actor ? channels.value.map((channel) => channel.userId) : [],
      );
    },
  );
  const { streamSession } = input;
  const recorded: Pick<ChatArchive, "message" | "redact" | "gap"> = {
    message(actor, message) {
      archive.message(actor, message);
      streamSession?.chat(message.channelId, message.userId, Date.parse(message.receivedAt));
    },
    redact: (actor, event) => archive.redact(actor, event),
    gap: (actor) => archive.gap(actor),
  };
  /** The logins IRC joins by, as chat lists the channels now. */
  const chatLogin = (channel: TwitchUserId) => {
    const listed = chatChannels();
    return listed.ok
      ? (listed.value.find((entry) => entry.userId === channel)?.login ?? null)
      : null;
  };
  /** Own and joined channels are pinned to EventSub; added ones fill its budget in the order they were added. */
  const readerLayout = (channels: readonly TwitchUserId[]): ChatReaderLayout => {
    const wanted = new Set(channels);
    const listed = chatChannels();
    const pinned = listed.ok
      ? listed.value
          .filter((entry) => entry.kind !== "monitored" && wanted.has(entry.userId))
          .map((entry) => entry.userId)
      : [];
    const owner = listed.ok ? listed.value[0]?.userId : undefined;
    const added = owner ? workspaceStore.added(owner) : null;
    if (added && !added.ok)
      console.error("owner_chat_reader_layout_failure", { code: added.error.code });
    return {
      pinned,
      added: added?.ok ? added.value.filter((channel) => wanted.has(channel)) : [],
    };
  };
  const chatSource = createHybridChatSource(
    input.chatSource ??
      createTwitchEventSubSource(input.clientId, { sessions: eventSub.sessions, holder: "chat" }),
    input.ircSource ??
      createIrcChatSource({
        transport: createIrcWebSocketTransport(),
        timers: systemIrcTimers,
        login: chatLogin,
      }),
    readerLayout,
  );
  const chatService = createTwitchChatService(
    accounts,
    chatSource,
    chatAccess,
    { now: () => now().toISOString(), id: () => crypto.randomUUID() },
    recorded,
    // Deleted messages stay visible to moderators; saved logs are still redacted.
    "keep",
  );
  const channelSource = input.channelSource ?? createTwitchChatChannels(fetch, input.clientId);
  const sender = input.chatSender ?? createTwitchChatSender(fetch, input.clientId);
  // Helix badge reads need no scopes; the owner's token and the public client ID are enough.
  const badgeService = createTwitchBadgeService(
    input.badgeSource ?? createTwitchBadgeSource(fetch, input.clientId),
    chatAccess,
    () => now().getTime(),
  );
  const moderationSource =
    input.moderationSource ??
    createTwitchModerationSource(fetch, input.clientId, () => now().getTime());
  const cardService = createTwitchUserCardService({
    source: input.userCardSource ?? createTwitchUserCardSource(fetch, input.clientId),
    role: (account, channel) => moderationSource.role(account, channel),
    now: () => now().getTime(),
  });
  // Third-party sets never receive the owner's token; native emotes use it with the public client.
  const emoteService = createChatEmoteService(
    input.emoteSource ?? createChatEmoteSource(fetch, input.clientId),
    chatAccess,
    () => now().getTime(),
  );
  const ownerNames = new Map<string, string>();
  /** Display names for `ids`, looked up with the owner's token where not known; a failed lookup leaves them unnamed. */
  const emoteOwners = async (account: TwitchAuthorizedAccount, ids: readonly TwitchUserId[]) => {
    const missing = ids.filter((id) => !ownerNames.has(id));
    for (let start = 0; start < missing.length; start += emoteOwnerBatch) {
      const values = missing.slice(start, start + emoteOwnerBatch);
      const found = await channelSource.resolve(account, { kind: "ids", values });
      if (!found.ok) {
        console.warn("owner_chat_emote_owner_lookup_failure", { code: found.error.code });
        break;
      }
      for (const channel of found.value) ownerNames.set(channel.userId, channel.name);
    }
    while (ownerNames.size > emoteOwnerNames) {
      const oldest = ownerNames.keys().next();
      if (oldest.done) break;
      ownerNames.delete(oldest.value);
    }
    return ownerNames;
  };
  /** The owner as the chat reader: the scopes Twitch granted at sign-in decide what chat can do. */
  const chatIdentity = (): LedgerResult<TwitchIdentity> => {
    const owner = identity(LedgerActor.owner);
    if (!owner.ok) return owner;
    const grant = input.hostOwner.read();
    if (!grant.ok) return grant;
    // The reader records gaps in saved-log state, which exists once the owner's chat settings do.
    const settings = workspaceStore.ensure(owner.value.userId, []);
    if (!settings.ok) return settings;
    return LedgerResult.ok({ ...owner.value, scopes: grant.value?.scopes ?? [] });
  };
  /** The owner's saved chat settings, created on first use with nothing added and logging off. */
  const ownerWorkspace = () => {
    const owner = identity(LedgerActor.owner);
    if (!owner.ok) return owner;
    const workspace = workspaceStore.ensure(owner.value.userId, []);
    return workspace.ok
      ? LedgerResult.ok({ owner: owner.value.userId, workspace: workspace.value })
      : workspace;
  };
  const monitored = (): LedgerResult<OwnerChatMonitored> => {
    const current = ownerWorkspace();
    return current.ok
      ? LedgerResult.ok({
          channels: current.value.workspace.channels,
          limit: chatWorkspaceLimits.channels,
        })
      : current;
  };
  /** Starts the owner's reader (or follows a changed channel list) so capture runs without an open chat view. */
  const startReader = () => {
    const owner = chatIdentity();
    if (!owner.ok) return owner;
    const first = chatChannels();
    if (!first.ok) return first;
    const channel = first.value[0];
    return channel ? chatService.snapshot(owner.value, channel.userId) : LedgerResult.ok(undefined);
  };
  const header = createChatHeader(
    input.headerSource ?? createTwitchChatHeaderSource(fetch, input.clientId),
    () => now().getTime(),
  );
  /** The owner's account, for a channel this device reads chat in. */
  const reading = async (channel: TwitchUserId) => {
    const owner = chatIdentity();
    if (!owner.ok) return owner;
    const allowed = chatAccess.authorize(owner.value, channel);
    if (!allowed.ok) return allowed;
    return accounts.account(owner.value.userId, false);
  };
  const logStatus = () => {
    const current = ownerWorkspace();
    return current.ok ? archive.status(current.value.owner) : current;
  };
  const recentSource = input.recentMessages ?? createRecentMessagesSource(fetch);
  /** Per channel: when recent chat was last read, or how its reads failed. */
  const recentReads = new Map<TwitchUserId, RecentRead>();
  /**
   * Recent chat for `channel` when this is a time to ask for it; otherwise what the last read means now (`not_needed`
   * after a read, `unavailable` after failures).
   */
  const readRecent = async (
    channel: TwitchUserId,
    login: string,
  ): Promise<
    | { readonly kind: "skipped"; readonly recent: ChatHistoryRecent }
    | { readonly kind: "read"; readonly result: LedgerResult<readonly TwitchChatMessage[]> }
  > => {
    const at = now().getTime();
    const last = recentReads.get(channel);
    if (last && !RecentRead.due(last, at))
      return { kind: "skipped", recent: last.kind === "read" ? "not_needed" : "unavailable" };
    const result = await recentSource.read(channel, login);
    recentReads.set(channel, RecentRead.after(last, result.ok, at));
    return { kind: "read", result };
  };
  const chat: OwnerChat = {
    channels() {
      const listed = chatChannels();
      if (!listed.ok) return listed;
      const routes = chatSource.routes(listed.value.map((entry) => entry.userId));
      return LedgerResult.ok(
        listed.value.map((entry) => {
          const reader = routes.get(entry.userId);
          return reader ? { ...entry, reader } : entry;
        }),
      );
    },
    monitored,
    async user(login) {
      const owner = identity(LedgerActor.owner);
      if (!owner.ok) return owner;
      const account = await accounts.account(owner.value.userId, false);
      if (!account.ok) return account;
      const resolved = await channelSource.resolve(account.value, { kind: "login", value: login });
      if (!resolved.ok) return resolved;
      const user = resolved.value[0];
      return user && resolved.value.length === 1
        ? LedgerResult.ok(user)
        : LedgerResult.error(
            "not_found",
            `No Twitch user is called ${login}. Check the spelling; nothing was sent.`,
          );
    },
    async card(channel, userId, fresh) {
      const owner = chatIdentity();
      if (!owner.ok) return owner;
      const allowed = chatAccess.authorize(owner.value, channel);
      if (!allowed.ok) return allowed;
      const account = await accounts.account(owner.value.userId, false);
      if (!account.ok) return account;
      // Their latest kept message gives the badge-derived parts (months, roles elsewhere); none is fine.
      const kept = chatService.snapshot(owner.value, channel);
      const latest = kept.ok
        ? (kept.value.messages.findLast((message) => message.userId === userId) ?? null)
        : null;
      return LedgerResult.ok(await cardService.card(account.value, channel, userId, latest, fresh));
    },
    async monitor(login) {
      const current = ownerWorkspace();
      if (!current.ok) return current;
      const account = await accounts.account(current.value.owner, false);
      if (!account.ok) return account;
      const resolved = await channelSource.resolve(account.value, { kind: "login", value: login });
      if (!resolved.ok) return resolved;
      const channel = resolved.value[0];
      if (!channel || resolved.value.length !== 1)
        return LedgerResult.error(
          "not_found",
          `No Twitch channel is called ${login}. Check the spelling; nothing was added.`,
        );
      const listed = chatChannels();
      if (!listed.ok) return listed;
      const known = listed.value.find((entry) => entry.userId === channel.userId);
      if (known && known.kind !== "monitored")
        return LedgerResult.error(
          "invalid_input",
          known.kind === "own"
            ? "That is your own channel; it is always in chat."
            : `${known.login} is already in chat as a workspace you joined.`,
        );
      const saved = workspaceStore.watch(current.value.owner, channel);
      if (!saved.ok) return saved;
      chatAccess.changed(current.value.owner);
      return monitored();
    },
    unmonitor(channel) {
      const current = ownerWorkspace();
      if (!current.ok) return current;
      const removed = workspaceStore.unwatch(current.value.owner, channel);
      if (!removed.ok) return removed;
      chatAccess.changed(current.value.owner);
      return monitored();
    },
    reorder(order) {
      const current = ownerWorkspace();
      if (!current.ok) return current;
      const saved = workspaceStore.reorder(current.value.owner, order);
      if (!saved.ok) return saved;
      chatAccess.changed(current.value.owner);
      return monitored();
    },
    async status() {
      const owner = chatIdentity();
      if (!owner.ok) return owner;
      const channels = chatChannels();
      if (!channels.ok) return channels;
      const account = await accounts.account(owner.value.userId, false);
      if (!account.ok) return account;
      return header.status(
        account.value,
        channels.value.map((channel) => channel.userId),
      );
    },
    async modes(channel) {
      const account = await reading(channel);
      return account.ok ? header.modes(account.value, channel) : account;
    },
    async chatters(channel, cursor) {
      const account = await reading(channel);
      return account.ok ? header.chatters(account.value, channel, cursor) : account;
    },
    logStatus,
    setLogging(policy) {
      const current = ownerWorkspace();
      if (!current.ok) return current;
      const { settings } = current.value.workspace;
      if (JSON.stringify(settings.preferences.logging) !== JSON.stringify(policy)) {
        // Only the logging policy changes; every other saved chat preference is written back as it was.
        const saved = workspaceStore.preferences(current.value.owner, settings.revision, {
          ...settings.preferences,
          logging: policy,
        });
        if (!saved.ok) return saved;
      }
      if (policy.kind === "on") {
        const started = startReader();
        if (!started.ok)
          console.error("owner_chat_log_reader_failure", { code: started.error.code });
      }
      return logStatus();
    },
    preferences() {
      const current = ownerWorkspace();
      return current.ok ? LedgerResult.ok(current.value.workspace.settings) : current;
    },
    savePreferences(expectedRevision, preferences) {
      const current = ownerWorkspace();
      if (!current.ok) return current;
      return workspaceStore.preferences(current.value.owner, expectedRevision, {
        ...preferences,
        logging: current.value.workspace.settings.preferences.logging,
      });
    },
    logs(query) {
      const current = ownerWorkspace();
      return current.ok ? archive.search(current.value.owner, query) : current;
    },
    async history(channel, query) {
      const owner = chatIdentity();
      if (!owner.ok) return owner;
      const allowed = chatAccess.authorize(owner.value, channel);
      if (!allowed.ok) return allowed;
      const live = chatService.snapshot(owner.value, channel);
      const shown = new Set(live.ok ? live.value.messages.map((message) => message.id) : []);
      const before = { messageId: query.beforeId ?? null, at: query.beforeAt ?? null };
      const saved = archive.history(owner.value.userId, channel, before, query.limit);
      if (!saved.ok) return saved;
      const messages = saved.value.messages.filter((message) => !shown.has(message.id));
      const done = (recent: ChatHistoryRecent, extra: readonly TwitchChatMessage[] = []) =>
        LedgerResult.ok({
          channelId: channel,
          messages: extra.length
            ? [...messages, ...extra].toSorted((a, b) => a.receivedAt.localeCompare(b.receivedAt))
            : messages,
          more: saved.value.more,
          recent,
        });
      if (saved.value.more || messages.length >= query.limit) return done("not_needed");
      const settings = ownerWorkspace();
      if (!settings.ok) return settings;
      if (!settings.value.workspace.settings.preferences.recentMessages) return done("off");
      const login = chatLogin(channel);
      if (!login) return done("unavailable");
      const recent = await readRecent(channel, login);
      if (recent.kind === "skipped") return done(recent.recent);
      if (!recent.result.ok) return done("unavailable");
      const known = new Set([...shown, ...messages.map((message) => message.id)]);
      const older = recent.result.value.filter(
        (message) =>
          !known.has(message.id) &&
          (query.beforeAt === undefined || message.receivedAt < query.beforeAt),
      );
      return done("loaded", older);
    },
    clearLogs(scope) {
      const current = ownerWorkspace();
      if (!current.ok) return current;
      const cleared =
        scope.kind === "all"
          ? archive.clear(current.value.owner)
          : archive.clearChannel(current.value.owner, scope.channelId);
      return cleared.ok ? logStatus() : cleared;
    },
    snapshot(channel) {
      const owner = chatIdentity();
      return owner.ok ? chatService.snapshot(owner.value, channel) : owner;
    },
    async send(message) {
      const owner = identity(LedgerActor.owner);
      if (!owner.ok) return owner;
      const allowed = chatAccess.authorize(owner.value, message.channelId);
      if (!allowed.ok) return allowed;
      const account = await accounts.account(owner.value.userId, false);
      if (!account.ok) return account;
      return sender.send(account.value.tokens.accessToken, owner.value.userId, message);
    },
    async badges(channel) {
      const owner = chatIdentity();
      if (!owner.ok) return owner;
      const allowed = chatAccess.authorize(owner.value, channel);
      if (!allowed.ok) return allowed;
      const account = await accounts.account(owner.value.userId, false);
      return account.ok ? badgeService.catalogue(account.value, channel) : account;
    },
    async emotes(channel) {
      const owner = chatIdentity();
      if (!owner.ok) return owner;
      const allowed = chatAccess.authorize(owner.value, channel);
      if (!allowed.ok) return allowed;
      const account = await accounts.account(owner.value.userId, false);
      if (!account.ok) return account;
      const catalogue = await emoteService.catalogue(account.value, channel);
      if (!catalogue.ok) return catalogue;
      const owners = await emoteOwners(account.value, OwnerChatEmotes.ownerIds(catalogue.value));
      return LedgerResult.ok(OwnerChatEmotes.from(catalogue.value, owners));
    },
  };

  const moderationService = createTwitchModerationService({
    auth: accounts,
    access: chatAccess,
    source: moderationSource,
    events:
      input.moderationEvents ??
      createTwitchModerationEvents(
        shared,
        () => now().toISOString(),
        () => crypto.randomUUID(),
        (actor, channel, moderated) => chatService.moderated(actor, channel, moderated),
      ),
    now: () => now().getTime(),
  });
  /** The owner's own account and the channel, when the channel is one this device reads. */
  const moderating = async (channel: TwitchUserId) => {
    const owner = chatIdentity();
    if (!owner.ok) return owner;
    const allowed = chatAccess.authorize(owner.value, channel);
    if (!allowed.ok) return allowed;
    return accounts.account(owner.value.userId, false);
  };
  const moderation: OwnerModeration = {
    async snapshot(channel) {
      const account = await moderating(channel);
      return account.ok ? moderationService.snapshot(account.value, channel) : account;
    },
    async act(channel, command) {
      const account = await moderating(channel);
      return account.ok ? moderationService.act(account.value, channel, command) : account;
    },
    async unbanRequests(channel, cursor) {
      const account = await moderating(channel);
      return account.ok ? moderationService.unbanRequests(account.value, channel, cursor) : account;
    },
    async reconnect(channel) {
      const account = await moderating(channel);
      return account.ok ? moderationService.reconnect(account.value, channel) : account;
    },
  };

  // Logging captures without an open chat view: resume the reader after a restart (recording the gap), and apply
  // retention now and every half hour.
  archive.maintain();
  const resumeLogging = (): LedgerResult<void> => {
    const owner = input.hostOwner.read();
    if (!owner.ok || !owner.value) return owner.ok ? LedgerResult.ok(undefined) : owner;
    const saved = workspaceStore.read(owner.value.userId);
    if (!saved.ok) return saved;
    if (saved.value?.settings.preferences.logging.kind !== "on") return LedgerResult.ok(undefined);
    archive.gap(owner.value.userId);
    const started = startReader();
    return started.ok ? LedgerResult.ok(undefined) : started;
  };
  const resumed = resumeLogging();
  if (!resumed.ok) console.error("owner_chat_log_resume_failure", { code: resumed.error.code });
  // A broadcast's chat figures need the reader running; it keeps running once started.
  const stopCounting = streamSession?.onBegin(() => {
    const started = startReader();
    if (!started.ok)
      console.warn("owner_stream_chat_count_unavailable", { code: started.error.code });
  });
  const retention = setInterval(() => archive.maintain(), 30 * 60_000);

  let closing: Promise<void> | null = null;
  return {
    chat,
    moderation,
    giveaways,
    calls,
    identity,
    signedOut(owner) {
      for (const notify of revokedListeners) notify(owner);
    },
    async signedIn() {
      const [callsBack, giveawaysBack] = await Promise.all([
        callCollector.resume("account_connected"),
        giveawayCollector.resume("account_connected"),
      ]);
      if (!callsBack.ok)
        console.error("game_call_sign_in_resume_failure", { code: callsBack.error.code });
      if (!giveawaysBack.ok)
        console.error("giveaway_sign_in_resume_failure", { code: giveawaysBack.error.code });
      const logging = resumeLogging();
      if (!logging.ok) console.error("owner_chat_log_resume_failure", { code: logging.error.code });
    },
    fingerprints() {
      const channels = roster.channels();
      const owner = channels.ok ? channels.value[0] : undefined;
      if (!owner) return { giveaways: "no-owner", calls: "no-owner" };
      const data = input.giveawayStore.snapshot(owner.userId, 1, 1);
      const pool = input.callStore.read(owner.userId);
      return {
        giveaways: JSON.stringify([
          data.ok ? data.value : data.error.code,
          giveawayCollector.status(owner.userId),
        ]),
        calls: JSON.stringify([
          pool.ok ? [pool.value.roundId, pool.value.revision] : pool.error.code,
          callCollector.status(owner.userId),
          catalogRefreshes,
        ]),
      };
    },
    giveawayActor(actor, freshnessMs) {
      const verified = identity(actor);
      if (!verified.ok) return verified;
      return LedgerResult.ok({
        identity: verified.value,
        role: () => input.roles.role(actor, freshnessMs),
      });
    },
    close() {
      stopCounting?.();
      clearInterval(retention);
      chatService.close();
      // Queued saved messages drain before the caller closes SQLite.
      archive.close();
      moderationService.close();
      closing ??= Promise.all([
        giveaways.close(),
        callCollector.close(),
        giveawayCollector.close(),
      ]).then(() => undefined);
      return closing;
    },
  };
}

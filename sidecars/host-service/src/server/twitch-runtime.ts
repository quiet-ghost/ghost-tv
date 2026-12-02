import { createTwitchTokenVault } from "../adapters/twitch/auth/twitch-token-vault";
import { createTwitchOAuthSource } from "../adapters/twitch/auth/twitch-oauth";
import { createTwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import type { TwitchAuthRuntime } from "../api/twitch/twitch-auth-api";
import { createTwitchChatService } from "@ghost-stream/domain/twitch/chat/twitch-chat-service.ts";
import { createTwitchEventSubSource } from "../adapters/twitch/chat/twitch-eventsub";
import { createTwitchChannelSource } from "../adapters/twitch/events/twitch-channel-source";
import { EventSubSessions } from "../adapters/twitch/eventsub/eventsub-session";
import { createGameCallMatcher } from "@ghost-stream/domain/twitch/calls/game-call-matcher.ts";
import { createGameCallCollector } from "@ghost-stream/domain/twitch/calls/game-call-collector.ts";
import { createGameCallService } from "@ghost-stream/domain/twitch/calls/game-call-service.ts";
import { twitchEventTimeSchema } from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import { readGamePickerRandom } from "../adapters/catalog/game-picker-random";
import { createChatEmoteSource } from "../adapters/twitch/chat/chat-emotes";
import { createChatEmoteService } from "@ghost-stream/domain/twitch/chat/chat-emote-service.ts";
import { createTwitchModerationSource } from "../adapters/twitch/moderation/twitch-moderation";
import { createTwitchModerationEvents } from "../adapters/twitch/moderation/twitch-moderation-events";
import { createTwitchModerationService } from "@ghost-stream/domain/twitch/moderation/twitch-moderation-service.ts";
import { createTwitchBadgeSource } from "../adapters/twitch/chat/twitch-chat-badges";
import { createTwitchBadgeService } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import type { TwitchSettings } from "./twitch-settings";
import type { TwitchAuthStore } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { GameCatalogStore } from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { GameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import type { GameCallStore } from "@ghost-stream/domain/twitch/calls/game-call-store.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createTwitchOverviewService } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { createTwitchOverviewSource } from "../adapters/twitch/overview/twitch-overview";
import { createSharedTwitchChannelSource } from "@ghost-stream/domain/twitch/events/shared-twitch-channel-source.ts";
import { createGiveawayCollector } from "@ghost-stream/domain/twitch/giveaways/giveaway-collector.ts";
import { createGiveawayService } from "@ghost-stream/domain/twitch/giveaways/giveaway-service.ts";
import type { GiveawayStore } from "@ghost-stream/domain/twitch/giveaways/giveaway-store.ts";
import { createTwitchGiveawaySource } from "../adapters/twitch/giveaways/twitch-giveaway-source";
import { createTwitchChatAccess } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { ChatWorkspaceStore } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { createChatWorkspaceService } from "@ghost-stream/domain/twitch/chat/chat-workspace-service.ts";
import { createTwitchChatChannels } from "../adapters/twitch/chat/twitch-chat-channels";
import { createChatArchive } from "@ghost-stream/domain/twitch/chat/chat-archive.ts";
import type { ChatLogStore } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import type { TwitchRoster } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

/** A complete Twitch runtime owns its readers, collector, maintenance and shutdown. */
export type TwitchRuntime = {
  readonly api: Required<TwitchAuthRuntime>;
  startMaintenance(): void;
  close(): Promise<void>;
};

/** Builds one account-bound service graph; listeners remain owned by the local server. */
export async function createTwitchRuntime({
  settings,
  origin,
  roster,
  authStore,
  catalogStore,
  callStore,
  giveawayStore,
  chatWorkspaceStore,
  chatLogStore,
  catalog,
  now,
}: {
  readonly settings: TwitchSettings;
  readonly origin: string;
  /** The host owner and paired members (live reads). */
  readonly roster: TwitchRoster;
  readonly authStore: TwitchAuthStore;
  readonly catalogStore: GameCatalogStore;
  readonly callStore: GameCallStore;
  readonly giveawayStore: GiveawayStore;
  readonly chatWorkspaceStore: ChatWorkspaceStore;
  readonly chatLogStore: ChatLogStore;
  readonly catalog: GameCatalogService;
  readonly now: () => Date;
}): Promise<LedgerResult<TwitchRuntime>> {
  const vault = await createTwitchTokenVault(settings.tokenKey, settings.clientId);
  if (!vault.ok) {
    return vault;
  }
  const chatAccess = createTwitchChatAccess(chatWorkspaceStore, roster);
  const auth = createTwitchAuthService({
    store: authStore,
    source: createTwitchOAuthSource(fetch, settings),
    vault: vault.value,
    roster,
    connectionOrigin: origin,
    now: () => now().getTime(),
    chatAccess,
  });
  const initial = await auth.maintain();
  if (!initial.ok) console.error("twitch_startup_validation_failure", { code: initial.error.code });
  const archive = createChatArchive(chatLogStore, chatWorkspaceStore, () => now().toISOString());
  const chat = createTwitchChatService(
    auth,
    createTwitchEventSubSource(settings.clientId),
    chatAccess,
    { now: () => now().toISOString(), id: () => crypto.randomUUID() },
    archive,
  );
  const resumeChat = async () => {
    const actors = chatWorkspaceStore.actors();
    if (!actors.ok) {
      console.error("chat_workspace_resume_failure", { code: actors.error.code });
      return;
    }
    for (const actor of actors.value) {
      const account = await auth.account(actor, false);
      if (!account.ok) continue;
      const channels = chatAccess.channels(account.value.identity);
      if (!channels.ok) {
        console.error("chat_workspace_resume_failure", { code: channels.error.code });
        continue;
      }
      const first = channels.value[0];
      if (first) {
        archive.gap(actor);
        const resumed = chat.snapshot(account.value.identity, first);
        if (!resumed.ok)
          console.error("chat_workspace_resume_failure", { code: resumed.error.code });
      }
    }
  };
  archive.maintain();
  await resumeChat();
  const matcher = createGameCallMatcher(catalogStore);
  const callClock = () => twitchEventTimeSchema.parse(now().toISOString());
  // Checkout readers use each actor's own token, so every connection keeps a session of its own.
  const eventSub = EventSubSessions.dedicated({ clientId: settings.clientId, fetcher: fetch });
  const ownerEvents = createSharedTwitchChannelSource(createTwitchChannelSource(eventSub));
  const giveawayCollector = createGiveawayCollector({
    store: giveawayStore,
    auth,
    source: ownerEvents,
    roster,
    now: callClock,
  });
  const collector = createGameCallCollector({
    store: callStore,
    matcher,
    auth,
    source: ownerEvents,
    reservedMessage: giveawayCollector.reservedMessage,
    roster,
    now: callClock,
  });
  const calls = createGameCallService({
    store: callStore,
    matcher,
    collector,
    catalog,
    roster,
    now: callClock,
    id: () => crypto.randomUUID(),
    random: readGamePickerRandom,
    chat,
  });
  const resumed = await collector.resume("restart");
  if (!resumed.ok) console.error("game_call_startup_resume_failure", { code: resumed.error.code });
  const announcements = giveawayStore.recoverAnnouncements();
  if (!announcements.ok)
    console.error("giveaway_announcement_recovery_failure", { code: announcements.error.code });
  const resumedGiveaways = await giveawayCollector.resume("restart");
  if (!resumedGiveaways.ok)
    console.error("giveaway_startup_resume_failure", { code: resumedGiveaways.error.code });
  const api: Required<TwitchAuthRuntime> = {
    auth,
    chat,
    workspace: createChatWorkspaceService(
      chatWorkspaceStore,
      chatAccess,
      createTwitchChatChannels(fetch, settings.clientId),
      archive,
      chat,
    ),
    calls,
    giveaways: createGiveawayService({
      store: giveawayStore,
      collector: giveawayCollector,
      auth,
      source: createTwitchGiveawaySource(fetch, settings.clientId, () => now().getTime()),
      roster,
      now: callClock,
      id: () => crypto.randomUUID(),
      random: readGamePickerRandom,
    }),
    overview: createTwitchOverviewService(
      createTwitchOverviewSource(fetch, settings.clientId, () => now().getTime()),
      roster,
      () => now().getTime(),
    ),
    emotes: createChatEmoteService(
      createChatEmoteSource(fetch, settings.clientId),
      chatAccess,
      () => now().getTime(),
    ),
    badges: createTwitchBadgeService(
      createTwitchBadgeSource(fetch, settings.clientId),
      chatAccess,
      () => now().getTime(),
    ),
    moderation: createTwitchModerationService({
      auth,
      access: chatAccess,
      source: createTwitchModerationSource(fetch, settings.clientId, () => now().getTime()),
      events: createTwitchModerationEvents(
        eventSub,
        () => now().toISOString(),
        () => crypto.randomUUID(),
      ),
      now: () => now().getTime(),
    }),
  };
  let maintenance: Promise<void> | null = null;
  let twitchTimer: ReturnType<typeof setInterval> | null = null;
  let closing: Promise<void> | null = null;
  function startMaintenance(): void {
    if (twitchTimer || closing) return;
    twitchTimer = setInterval(() => {
      archive.maintain();
      if (maintenance) return;
      maintenance = auth
        .maintain()
        .then((result) => {
          if (!result.ok)
            console.error("twitch_periodic_validation_failure", { code: result.error.code });
        })
        .catch(() => {
          console.error("twitch_periodic_validation_failure", { code: "unexpected_failure" });
        })
        .finally(() => {
          maintenance = null;
        });
    }, 30 * 60_000);
  }

  return LedgerResult.ok({
    api,
    startMaintenance,
    close() {
      if (closing) return closing;
      if (twitchTimer) clearInterval(twitchTimer);
      chat.close();
      archive.close();
      api.moderation.close();
      closing = Promise.all([
        api.giveaways.close(),
        collector.close(),
        giveawayCollector.close(),
        maintenance,
      ]).then(() => undefined);
      return closing;
    },
  });
}

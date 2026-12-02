import { LedgerResult } from "../../ledger-result";
import { enrolledChannel, TwitchIdentity } from "../auth/twitch-identity";
import type {
  TwitchIdentity as Identity,
  TwitchRoster,
  TwitchUserId,
} from "../auth/twitch-identity";
import type { GameCallStore } from "./game-call-store";
import { GameCallMatcher } from "./game-call-matcher";
import type { GameCallMatcherSource } from "./game-call-matcher";
import { GameCallRules } from "./game-call-rules";
import type {
  GameCallAction,
  GameCallCommand,
  GameCallExpected,
  GameCallGame,
  GameCallSnapshot,
} from "./game-call-pool";
import type { GameCallVersion } from "./game-call-pool";
import type { GameCatalogService } from "../../catalog/game-catalog-service";
import type { GameCallCollector } from "./game-call-collector";
import type { TwitchChatService } from "../chat/twitch-chat-service";

/** Pool access follows verified Twitch identity; catalogue resolution and collector setup finish before transactional edits. */
export function createGameCallService(dependencies: {
  readonly store: GameCallStore;
  readonly matcher: GameCallMatcherSource;
  readonly collector: GameCallCollector;
  readonly catalog: GameCatalogService;
  readonly roster: TwitchRoster;
  readonly now: () => string;
  readonly id: () => string;
  readonly random: () => number;
  readonly chat?: TwitchChatService;
}) {
  const { store, matcher, collector, catalog, roster, now, id, random } = dependencies;
  const authorize = (identity: Identity, channel: TwitchUserId) =>
    enrolledChannel(roster, channel) && TwitchIdentity.canManagePool(identity, channel)
      ? LedgerResult.ok(undefined)
      : LedgerResult.error<never>(
          "access_denied",
          "Only the channel owner or a member with the calls permission can manage this game-call pool.",
        );
  const target = async (
    input: Extract<GameCallCommand, { kind: "review" | "alias" }>["target"],
  ): Promise<LedgerResult<GameCallGame>> => {
    if (input.kind === "custom") return GameCallMatcher.custom(input.title);
    const resolved = await catalog.resolve(input.slug, AbortSignal.timeout(15_000));
    if (!resolved.ok) return resolved;
    return LedgerResult.ok({
      kind: "catalog",
      slug: input.slug,
      key: `catalog:${resolved.value.key}`,
      title: resolved.value.title,
      provider: resolved.value.provider,
    });
  };
  return {
    collector,
    version(identity: Identity, channel: TwitchUserId): LedgerResult<GameCallVersion> {
      const permission = authorize(identity, channel);
      if (!permission.ok) return permission;
      const pool = store.read(channel);
      if (!pool.ok)
        return pool.error.code === "not_found"
          ? LedgerResult.ok({ kind: "absent", channelId: channel })
          : pool;
      return LedgerResult.ok({
        kind: "ready",
        channelId: channel,
        roundId: pool.value.roundId,
        revision: pool.value.revision,
        collector: collector.status(channel).kind,
      });
    },
    async snapshot(
      identity: Identity,
      channel: TwitchUserId,
      gamePage = 1,
      pendingPage = 1,
      callPage = 1,
    ): Promise<LedgerResult<GameCallSnapshot>> {
      const permission = authorize(identity, channel);
      if (!permission.ok) return permission;
      const initialized = store.ensure(channel, id(), now());
      if (!initialized.ok) return initialized;
      const index = await matcher.load();
      if (!index.ok) return index;
      const current = store.read(channel);
      if (!current.ok) return current;
      const pool = GameCallRules.reconcile(current.value, index.value);
      const drawn = store.recent(channel);
      if (!drawn.ok) return drawn;
      const excluded = new Set(pool.excluded.map((game) => game.key));
      const groups = GameCallRules.candidates(pool).map((entry) => ({
        game: entry.game,
        supporters: entry.supporters,
        callers: entry.callers,
        excluded: excluded.has(entry.game.key),
      }));
      for (const game of pool.excluded)
        if (!groups.some((entry) => entry.game.key === game.key))
          groups.push({ game, supporters: 0, callers: [], excluded: true });
      const pending = pool.viewers.flatMap((entry) =>
        entry.pending ? [{ viewerId: entry.id, name: entry.name, proposal: entry.pending }] : [],
      );
      const calls = pool.viewers
        .filter((entry) => entry.accepted && entry.moderation?.kind !== "banned")
        .toSorted(
          (a, b) =>
            (b.latest?.at ?? "").localeCompare(a.latest?.at ?? "") || a.id.localeCompare(b.id),
        )
        .flatMap((entry) =>
          entry.accepted
            ? [
                {
                  viewerId: entry.id,
                  name: entry.name,
                  game: entry.accepted.game,
                  excluded: excluded.has(entry.accepted.game.key),
                },
              ]
            : [],
        );
      const callerPage = Math.min(callPage, Math.max(1, Math.ceil(calls.length / 50)));
      const activePage = Math.min(gamePage, Math.max(1, Math.ceil(groups.length / 50)));
      const reviewPage = Math.min(pendingPage, Math.max(1, Math.ceil(pending.length / 50)));
      let status = collector.status(channel);
      if (status.kind === "idle" && pool.collection.kind === "listening")
        status = {
          kind: "unavailable",
          message:
            "Saved collection is enabled but its owner connection is unavailable. Connect the owner and resume collection.",
        };
      return LedgerResult.ok({
        channelId: channel,
        roundId: pool.roundId,
        revision: pool.revision,
        collection: pool.collection,
        health: pool.health,
        collector: status,
        viewerCount: pool.viewers.filter((entry) => entry.accepted || entry.pending).length,
        eligibleCount: groups.filter((entry) => !entry.excluded && entry.supporters > 0).length,
        catalogSize: index.value.games.length,
        calls: calls.slice((callerPage - 1) * 50, callerPage * 50),
        callPage: callerPage,
        callTotal: calls.length,
        games: groups.slice((activePage - 1) * 50, activePage * 50),
        gamePage: activePage,
        gameTotal: groups.length,
        pending: pending.slice((reviewPage - 1) * 50, reviewPage * 50),
        pendingPage: reviewPage,
        pendingTotal: pending.length,
        aliases: pool.aliases,
        draws: [...drawn.value],
      });
    },
    async change(
      identity: Identity,
      channel: TwitchUserId,
      expected: GameCallExpected,
      command: GameCallCommand,
    ) {
      const permission = authorize(identity, channel);
      if (!permission.ok) return permission;
      let action: GameCallAction;
      if (command.kind === "manual") {
        const retained = dependencies.chat?.snapshot(identity, channel);
        if (!retained?.ok)
          return LedgerResult.error(
            "access_denied",
            "Open the channel's authenticated chat before adding a retained message as a call.",
          );
        const message = retained.value.messages.find((entry) => entry.id === command.messageId);
        if (!message || (message.source && message.source.channelId !== channel))
          return LedgerResult.error(
            "not_found",
            "The original message is no longer retained in this channel, or came from another Shared Chat channel. Ask the viewer to submit a new call.",
          );
        const game = await target(command.target);
        if (!game.ok) return game;
        action = {
          kind: "manual",
          viewerId: message.userId,
          name: message.name,
          messageId: message.id,
          submitted: message.text.slice(0, 120),
          actorId: identity.userId,
          game: game.value,
        };
      } else if (command.kind === "review" || command.kind === "alias") {
        const game = await target(command.target);
        if (!game.ok) return game;
        action =
          command.kind === "review"
            ? {
                kind: "review",
                viewerId: command.viewerId,
                proposalId: command.proposalId,
                saveAlias: command.saveAlias,
                game: game.value,
              }
            : { kind: "alias", name: command.name, game: game.value };
      } else action = command;
      const index = await matcher.load();
      if (!index.ok) return index;
      if (command.kind === "start") {
        const current = store.read(channel);
        if (!current.ok) return current;
        if (!GameCallRules.matches(current.value, expected)) return GameCallRules.conflict();
        const started = await collector.start(channel);
        if (!started.ok) return started;
      }
      return store.change(channel, expected, action, index.value, now(), id());
    },
    async draw(
      identity: Identity,
      channel: TwitchUserId,
      expected: GameCallExpected,
      operationId: string,
    ) {
      const permission = authorize(identity, channel);
      if (!permission.ok) return permission;
      await collector.flush(channel);
      const index = await matcher.load();
      return index.ok
        ? store.draw(channel, expected, operationId, identity.userId, index.value, now(), random)
        : index;
    },
    async search(
      identity: Identity,
      channel: TwitchUserId,
      query: string,
    ): Promise<LedgerResult<{ games: readonly GameCallGame[] }>> {
      const permission = authorize(identity, channel);
      if (!permission.ok) return permission;
      const index = await matcher.load();
      if (!index.ok) return index;
      const needle = GameCallMatcher.normalize(query);
      return LedgerResult.ok({
        games: index.value.games
          .filter(
            (game) =>
              GameCallMatcher.normalize(game.title).includes(needle) ||
              (game.kind === "catalog" && GameCallMatcher.normalize(game.slug).includes(needle)),
          )
          .slice(0, 20),
      });
    },
    async refreshCatalog(identity: Identity, channel: TwitchUserId) {
      const permission = authorize(identity, channel);
      return permission.ok ? catalog.refresh() : permission;
    },
  };
}
export type GameCallService = ReturnType<typeof createGameCallService>;

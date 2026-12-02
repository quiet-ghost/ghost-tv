import { LedgerResult } from "../../ledger-result";
import { GamePicker } from "../../catalog/game-picker";
import { GameCallMatcher } from "./game-call-matcher";
import type { TwitchUserId } from "../auth/twitch-identity";
import type {
  GameCallAction,
  GameCallCatalog,
  GameCallDisposition,
  GameCallExpected,
  GameCallGame,
  GameCallGapReason,
  GameCallPool,
  GameCallReceipt,
  GameCallSubmission,
  GameCallViewer,
} from "./game-call-pool";
import type { TwitchChannelModeration } from "../events/twitch-channel-event";

type GameCallIngestion = { pool: GameCallPool; disposition: GameCallDisposition };

const conflict = () =>
  LedgerResult.error<never>(
    "game_call_conflict",
    "The game-call pool changed in another tab or a new call arrived. Refresh the pool and retry; no competing edit was overwritten.",
  );
const next = (state: GameCallPool): GameCallPool => ({ ...state, revision: state.revision + 1 });
const follows = (left: { at: string; id: string }, right: { at: string; id: string }) =>
  left.at > right.at || (left.at === right.at && left.id > right.id);
const viewer = (id: TwitchUserId, name: string): GameCallViewer => ({
  id,
  name,
  latest: null,
  moderation: null,
  accepted: null,
  pending: null,
  deferred: null,
});
function latestChoice(entry: GameCallViewer): GameCallViewer["deferred"] {
  if (entry.deferred) return entry.deferred;
  if (entry.pending && entry.pending.id === entry.latest?.id)
    return { kind: "pending", value: entry.pending };
  if (entry.accepted && entry.accepted.messageId === entry.latest?.id)
    return { kind: "accepted", value: entry.accepted };
  return null;
}
const replaceViewer = (state: GameCallPool, value: GameCallViewer) => {
  const index = state.viewers.findIndex((entry) => entry.id === value.id);
  return index < 0
    ? [...state.viewers, value]
    : state.viewers.map((entry, position) => (position === index ? value : entry));
};

/** Pure pool transitions are called inside SQLite transactions after re-reading the latest revision. */
export const GameCallRules = {
  conflict,
  create(channelId: TwitchUserId, roundId: string, at: string): GameCallPool {
    return {
      channelId,
      roundId,
      roundStartedAt: at,
      revision: 0,
      generation: 0,
      collection: { kind: "paused" },
      health: { kind: "complete" },
      viewers: [],
      aliases: [],
      excluded: [],
    };
  },
  matches(state: GameCallPool, expected: GameCallExpected): boolean {
    return state.roundId === expected.roundId && state.revision === expected.revision;
  },
  reconcile(state: GameCallPool, catalog: GameCallCatalog): GameCallPool {
    const game = (value: GameCallGame) =>
      value.kind === "catalog" ? (catalog.bySlug.get(value.slug) ?? value) : value;
    return {
      ...state,
      viewers: state.viewers.map((entry) => ({
        ...entry,
        accepted: entry.accepted ? { ...entry.accepted, game: game(entry.accepted.game) } : null,
        pending: entry.pending
          ? { ...entry.pending, candidates: entry.pending.candidates.map(game) }
          : null,
        deferred:
          entry.deferred?.kind === "accepted"
            ? {
                kind: "accepted",
                value: { ...entry.deferred.value, game: game(entry.deferred.value.game) },
              }
            : entry.deferred?.kind === "pending"
              ? {
                  kind: "pending",
                  value: {
                    ...entry.deferred.value,
                    candidates: entry.deferred.value.candidates.map(game),
                  },
                }
              : null,
      })),
      aliases: state.aliases.map((entry) => ({ ...entry, game: game(entry.game) })),
      excluded: [
        ...new Map(
          state.excluded.map((entry) => {
            const current = game(entry);
            return [current.key, current];
          }),
        ).values(),
      ],
    };
  },
  gap(state: GameCallPool, reason: GameCallGapReason, at: string): GameCallPool {
    return {
      ...next(state),
      generation: state.generation + 1,
      collection:
        state.collection.kind === "listening"
          ? { kind: "listening", openedAt: at }
          : state.collection,
      health: {
        kind: "incomplete",
        reason,
        since: state.health.kind === "incomplete" ? state.health.since : at,
        gaps: state.health.kind === "incomplete" ? state.health.gaps + 1 : 1,
      },
    };
  },
  ingest(
    state: GameCallPool,
    input: GameCallSubmission,
    catalog: GameCallCatalog,
  ): GameCallIngestion {
    const ignore = (reason: "inactive" | "stale" | "banned" | "capacity") => ({
      pool: state,
      disposition: { kind: "ignored", reason } as const,
    });
    const message = input.message;
    if (
      state.collection.kind !== "listening" ||
      state.generation !== input.generation ||
      state.roundId !== input.roundId ||
      message.channelId !== state.channelId ||
      message.sourceChannelId !== state.channelId ||
      message.order.at < state.collection.openedAt
    )
      return ignore("inactive");
    const current = state.viewers.find((entry) => entry.id === message.viewerId);
    if (
      current?.latest &&
      (!follows(message.order, current.latest) || current.latest.id === message.order.id)
    )
      return ignore("stale");
    if (current?.moderation && !follows(message.order, current.moderation.order))
      return ignore("banned");
    if (!current && state.viewers.length >= 500)
      return {
        pool:
          state.health.kind === "incomplete" && state.health.reason === "capacity"
            ? state
            : GameCallRules.gap(state, "capacity", message.order.at),
        disposition: { kind: "ignored", reason: "capacity" },
      };
    const reconciled = GameCallRules.reconcile(state, catalog);
    const previous =
      reconciled.viewers.find((entry) => entry.id === message.viewerId) ??
      viewer(message.viewerId, message.name);
    const updated: GameCallViewer = {
      ...previous,
      name: message.name,
      latest: message.order,
      accepted:
        input.match.kind === "matched"
          ? {
              game: input.match.game,
              submitted: input.submitted,
              messageId: message.order.id,
              origin: { kind: "chat" },
            }
          : previous.accepted,
      pending:
        input.match.kind === "unmatched"
          ? {
              id: message.order.id,
              submitted: input.submitted,
              candidates: [...input.match.candidates],
            }
          : null,
      deferred: null,
    };
    if (previous.moderation?.kind === "banned") {
      updated.deferred = latestChoice(updated);
      updated.accepted = null;
      updated.pending = null;
      return {
        pool: { ...next(reconciled), viewers: replaceViewer(reconciled, updated) },
        disposition: { kind: "ignored", reason: "banned" },
      };
    }
    return {
      pool: { ...next(reconciled), viewers: replaceViewer(reconciled, updated) },
      disposition: { kind: input.match.kind === "matched" ? "accepted" : "pending" },
    };
  },
  moderate(state: GameCallPool, event: TwitchChannelModeration): GameCallPool {
    if (event.channelId !== state.channelId || event.order.at < state.roundStartedAt) return state;
    const current = state.viewers.find((entry) => entry.id === event.viewerId);
    if (current?.moderation && !follows(event.order, current.moderation.order)) return state;
    if (!current && state.viewers.length >= 500) return state;
    const previous = current ?? viewer(event.viewerId, event.name);
    const laterChoice =
      previous.latest && follows(previous.latest, event.order) ? latestChoice(previous) : null;
    const updated: GameCallViewer = {
      ...previous,
      moderation: { kind: event.action === "ban" ? "banned" : "allowed", order: event.order },
      accepted:
        event.action === "ban"
          ? null
          : previous.deferred
            ? laterChoice?.kind === "accepted"
              ? laterChoice.value
              : null
            : previous.accepted,
      pending:
        event.action === "ban"
          ? null
          : previous.deferred
            ? laterChoice?.kind === "pending"
              ? laterChoice.value
              : null
            : previous.pending,
      deferred: event.action === "ban" ? laterChoice : null,
    };
    return { ...next(state), viewers: replaceViewer(state, updated) };
  },
  change(
    state: GameCallPool,
    action: GameCallAction,
    catalog: GameCallCatalog,
    at: string,
    roundId: string,
  ): LedgerResult<GameCallPool> {
    const pool = GameCallRules.reconcile(state, catalog);
    if (action.kind === "manual") {
      const existing = pool.viewers.find((entry) => entry.id === action.viewerId);
      if (
        existing?.latest ||
        existing?.accepted ||
        existing?.pending ||
        existing?.moderation?.kind === "banned"
      )
        return LedgerResult.error(
          "game_call_conflict",
          "This viewer already has a call or ordering fence in this round. Manage their current entry in Game calls instead; an older chat message cannot replace it.",
        );
      if (!existing && pool.viewers.length >= 500)
        return LedgerResult.error(
          "invalid_input",
          "This round reached its 500-viewer limit. Clear the round before adding another caller.",
        );
      const added: GameCallViewer = {
        ...(existing ?? viewer(action.viewerId, action.name)),
        latest: { id: action.messageId, at },
        accepted: {
          game: action.game,
          messageId: action.messageId,
          submitted: action.submitted,
          origin: { kind: "operator", actorId: action.actorId },
        },
        pending: null,
        deferred: null,
      };
      let changed = { ...next(pool), viewers: replaceViewer(pool, added) };
      if (action.game.kind === "custom" && GameCallMatcher.command(`!${action.game.title}`)) {
        const aliased = GameCallRules.alias(changed, action.game.title, action.game);
        if (!aliased.ok) return aliased;
        changed = { ...aliased.value, revision: pool.revision + 1 };
      }
      return LedgerResult.ok(changed);
    }
    if (action.kind === "start" || action.kind === "stop")
      return LedgerResult.ok({
        ...next(pool),
        generation: pool.generation + 1,
        collection:
          action.kind === "start" ? { kind: "listening", openedAt: at } : { kind: "paused" },
      });
    if (action.kind === "clear")
      return LedgerResult.ok({
        ...next(pool),
        roundId,
        roundStartedAt: at,
        generation: pool.generation + 1,
        collection:
          pool.collection.kind === "listening"
            ? { kind: "listening", openedAt: at }
            : pool.collection,
        health: { kind: "complete" },
        viewers: [],
        excluded: [],
      });
    if (action.kind === "restore") {
      const previous = state.excluded.find((game) => game.key === action.gameKey);
      const key =
        previous?.kind === "catalog"
          ? (catalog.bySlug.get(previous.slug)?.key ?? previous.key)
          : action.gameKey;
      return LedgerResult.ok({
        ...next(pool),
        excluded: pool.excluded.filter((game) => game.key !== key),
      });
    }
    if (action.kind === "unalias")
      return LedgerResult.ok({
        ...next(pool),
        aliases: pool.aliases.filter(
          (alias) => alias.name !== GameCallMatcher.normalize(action.name),
        ),
      });
    if (action.kind === "alias") return GameCallRules.alias(pool, action.name, action.game);
    const current = pool.viewers.find((entry) => entry.id === action.viewerId);
    if (!current)
      return LedgerResult.error(
        "not_found",
        "This viewer has no call in the current round. Refresh the pool.",
      );
    if (action.kind === "remove")
      return LedgerResult.ok({
        ...next(pool),
        viewers: replaceViewer(pool, { ...current, accepted: null, pending: null, deferred: null }),
      });
    if (
      !current.pending ||
      current.pending.id !== action.proposalId ||
      current.latest?.id !== action.proposalId ||
      current.moderation?.kind === "banned"
    )
      return conflict();
    if (action.kind === "reject")
      return LedgerResult.ok({
        ...next(pool),
        viewers: replaceViewer(pool, { ...current, pending: null }),
      });
    let reviewed = {
      ...pool,
      viewers: replaceViewer(pool, {
        ...current,
        accepted: {
          game: action.game,
          submitted: current.pending.submitted,
          messageId: current.pending.id,
          origin: { kind: "chat" },
        },
        pending: null,
      }),
    };
    if (
      action.game.kind === "custom" &&
      GameCallMatcher.command(`!${action.game.title}`) !== null
    ) {
      const saved = GameCallRules.alias(reviewed, action.game.title, action.game);
      if (!saved.ok) return saved;
      reviewed = saved.value;
    }
    if (action.saveAlias) {
      const saved = GameCallRules.alias(reviewed, current.pending.submitted, action.game);
      if (!saved.ok) return saved;
      reviewed = saved.value;
    }
    return LedgerResult.ok({ ...reviewed, revision: state.revision + 1 });
  },
  alias(pool: GameCallPool, text: string, game: GameCallGame): LedgerResult<GameCallPool> {
    if (GameCallMatcher.command(`!${text}`) === null)
      return LedgerResult.error(
        "invalid_input",
        "Use a game alias of 1–120 characters that is not a reserved chat command.",
      );
    const names = new Set([GameCallMatcher.normalize(text)]);
    if (game.kind === "custom" && GameCallMatcher.command(`!${game.title}`) !== null)
      names.add(GameCallMatcher.normalize(game.title));
    const aliases = [
      ...pool.aliases.filter((entry) => !names.has(entry.name)),
      ...[...names].map((name) => ({ name, game })),
    ];
    if (aliases.length > 200)
      return LedgerResult.error(
        "invalid_input",
        "This channel has 200 aliases. Remove an unused alias before adding another.",
      );
    return LedgerResult.ok({ ...next(pool), aliases });
  },
  candidates(pool: GameCallPool) {
    const grouped = new Map<string, GameCallReceipt["winner"]>();
    for (const entry of pool.viewers) {
      if (!entry.accepted || entry.moderation?.kind === "banned") continue;
      const game = entry.accepted.game;
      const candidate = grouped.get(game.key) ?? { game, supporters: 0, callers: [] };
      candidate.supporters++;
      candidate.callers.push({ id: entry.id, name: entry.name, origin: entry.accepted.origin });
      grouped.set(game.key, candidate);
    }
    return [...grouped.values()].toSorted((left, right) =>
      left.game.key.localeCompare(right.game.key),
    );
  },
  draw(
    state: GameCallPool,
    catalog: GameCallCatalog,
    actorId: TwitchUserId,
    operationId: string,
    at: string,
    random: () => number,
  ): LedgerResult<{ pool: GameCallPool; receipt: GameCallReceipt }> {
    const pool = GameCallRules.reconcile(state, catalog);
    const excluded = new Set(pool.excluded.map((entry) => entry.key));
    const candidates = GameCallRules.candidates(pool).filter(
      (entry) => !excluded.has(entry.game.key),
    );
    if (candidates.length === 0)
      return LedgerResult.error(
        "invalid_input",
        "No eligible games remain. Collect more calls or restore a previously drawn game.",
      );
    if (pool.excluded.length >= 500)
      return LedgerResult.error(
        "invalid_input",
        "This round has 500 excluded winners. Restore a game or clear the round before drawing another.",
      );
    const winner = candidates[GamePicker.randomIndex(candidates.length, random)];
    if (!winner)
      return LedgerResult.error(
        "request_failed",
        "The game-call draw could not select a candidate. Refresh and retry; no result was saved.",
      );
    return LedgerResult.ok({
      pool: { ...next(pool), excluded: [...pool.excluded, winner.game] },
      receipt: {
        operationId,
        channelId: pool.channelId,
        roundId: pool.roundId,
        actorId,
        expectedRevision: state.revision,
        revision: state.revision + 1,
        drawnAt: at,
        coverage: pool.health,
        candidates,
        winner,
      },
    });
  },
} as const;

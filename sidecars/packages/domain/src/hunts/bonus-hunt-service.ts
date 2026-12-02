import { BonusHunt } from "./bonus-hunt";
import type { BonusForecast } from "./bonus-hunt";
import { BonusHuntCommand } from "./bonus-hunt-command";
import { BonusHuntForecast } from "./bonus-hunt-forecast";
import { BonusHuntFx } from "./bonus-hunt-fx";
import type { FxSource, FxStore } from "../fx/fx-report";
import type { LedgerFailure } from "../ledger-result";
import { LedgerResult } from "../ledger-result";
import type { BonusHuntStore } from "./bonus-hunt-store";
import type { GameCatalogStore } from "../catalog/game-catalog";
import type { BonusHuntCommand as HuntCommand } from "./bonus-hunt";

/** Resolves hunt command metadata and rates before the revision-checked save. */
export function createBonusHuntService(
  hunts: Pick<BonusHuntStore, "read" | "save" | "pastBonuses">,
  catalog: Pick<GameCatalogStore, "find">,
  fx: FxStore,
  fxSource: FxSource,
  now: () => Date,
  idSource: () => string,
) {
  return {
    async command(
      owner: string,
      id: string,
      revision: number,
      command: HuntCommand,
      signal: AbortSignal,
    ): Promise<LedgerResult<{ hunt: BonusHunt; warning: LedgerFailure | null }>> {
      const current = await hunts.read(owner, id);
      if (!current.ok) return { ok: false, error: current.error };
      if (current.value.revision !== revision)
        return {
          ok: false,
          error: {
            code: "hunt_conflict",
            message:
              "This hunt changed in another tab. Your input is preserved; reload before retrying.",
          },
        };
      const timestamp = now().toISOString();
      let forecast: BonusForecast = { kind: "unavailable" };
      if (command.kind === "add" || command.kind === "edit") {
        if (command.entry.game.source === "catalog") {
          const game = await catalog.find(command.entry.game.key);
          if (!game.ok) return { ok: false, error: game.error };
          command.entry.game = game.value;
        } else
          command.entry.game.key = BonusHunt.gameKey(
            command.entry.game.provider,
            command.entry.game.title,
          );
        const previous =
          command.kind === "edit"
            ? current.value.entries.find((entry) => entry.id === command.entryId)
            : null;
        if (
          previous &&
          previous.game.key === command.entry.game.key &&
          BonusHunt.badgeKey(previous.badge) === BonusHunt.badgeKey(command.entry.badge)
        )
          forecast = previous.forecast;
        else {
          const history = await hunts.pastBonuses(owner, command.entry.game.key, current.value.id);
          if (!history.ok) return { ok: false, error: history.error };
          forecast = BonusHuntForecast.baseline(
            history.value,
            command.entry.badge,
            current.value.fallbackExpectedX,
            timestamp,
          );
        }
      }
      const changed = BonusHuntCommand.apply(
        current.value,
        command,
        timestamp,
        idSource(),
        forecast,
      );
      if (!changed.ok) return { ok: false, error: changed.error };
      let next = changed.value;
      let warning: LedgerFailure | null = null;
      if (command.kind === "add" || command.kind === "edit" || command.kind === "rates") {
        const cached = await fx.readQuotes();
        if (!cached.ok) return { ok: false, error: cached.error };
        next = BonusHuntFx.capture(next, cached.value);
        if (BonusHuntFx.missing(next).length) {
          const loaded = await fxSource.load(
            next.fx.asOf,
            next.fx.asOf,
            AbortSignal.any([signal, AbortSignal.timeout(20_000)]),
          );
          if (loaded.ok) {
            const savedRates = await fx.saveQuotes(loaded.value);
            if (!savedRates.ok) return { ok: false, error: savedRates.error };
            next = BonusHuntFx.capture(next, loaded.value);
          } else if (command.kind === "rates") return { ok: false, error: loaded.error };
          else warning = loaded.error;
        }
      }
      const saved = await hunts.save(owner, revision, next);
      return saved.ok ? LedgerResult.ok({ hunt: saved.value, warning }) : saved;
    },
  };
}

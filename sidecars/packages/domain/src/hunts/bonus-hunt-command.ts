import { BonusHunt, bonusHuntSchema } from "./bonus-hunt";
import type { BonusEntry, BonusForecast, BonusHuntCommand as HuntCommand } from "./bonus-hunt";
import { LedgerResult } from "../ledger-result";

const invalid = (message: string) => LedgerResult.error<BonusHunt>("invalid_input", message);

/** Pure hunt transitions preserve queue identity and distinguish navigation from a payout. */
export const BonusHuntCommand = {
  apply(
    hunt: BonusHunt,
    command: HuntCommand,
    now: string,
    entryId: string,
    forecast: BonusForecast,
  ): LedgerResult<BonusHunt> {
    if (!BonusHunt.active(hunt) && command.kind !== "reopen")
      return invalid("Reopen this finished hunt before making corrections.");
    let next: BonusHunt = { ...hunt, updatedAt: now };
    switch (command.kind) {
      case "add":
      case "edit": {
        if (hunt.phase.kind !== "collecting")
          return invalid(
            "Return to collection to add or edit bonuses. Saved payouts will be kept.",
          );
        const existing =
          command.kind === "edit"
            ? hunt.entries.find((entry) => entry.id === command.entryId)
            : null;
        if (command.kind === "edit" && !existing)
          return invalid("This bonus is no longer in the hunt. Reload the list.");
        if (existing?.result.kind === "opened")
          return invalid(
            "This bonus already has a result. Correct its payout from the opening screen.",
          );
        if (command.kind === "add" && hunt.entries.length >= 500)
          return invalid(
            "This hunt already has 500 bonuses. Finish or archive it before creating another.",
          );
        const entry: BonusEntry = {
          id: existing?.id ?? entryId,
          game: command.entry.game,
          currency: command.entry.currency,
          stakeUnits: command.entry.stake,
          badge: command.entry.badge,
          note: command.entry.note,
          collectedAt: existing?.collectedAt ?? now,
          result: { kind: "unopened" },
          forecast,
        };
        next = {
          ...next,
          entries: existing
            ? hunt.entries.map((row) => (row.id === existing.id ? entry : row))
            : [...hunt.entries, entry],
        };
        break;
      }
      case "remove": {
        const entry = hunt.entries.find((row) => row.id === command.entryId);
        if (hunt.phase.kind !== "collecting" || !entry || entry.result.kind !== "unopened")
          return invalid("Only an unopened bonus in the collection can be removed.");
        next = {
          ...next,
          phase: {
            kind: "collecting",
            resumeEntryId:
              hunt.phase.resumeEntryId === command.entryId ? null : hunt.phase.resumeEntryId,
          },
          entries: hunt.entries.filter((row) => row.id !== command.entryId),
        };
        break;
      }
      case "order": {
        const entries = new Map(hunt.entries.map((entry) => [entry.id, entry]));
        if (
          command.entryIds.length !== entries.size ||
          new Set(command.entryIds).size !== entries.size ||
          command.entryIds.some((id) => !entries.has(id))
        )
          return invalid(
            "Opening order must contain every bonus exactly once. Reload the hunt and retry.",
          );
        next = {
          ...next,
          entries: command.entryIds.flatMap((id) => {
            const entry = entries.get(id);
            return entry ? [entry] : [];
          }),
        };
        break;
      }
      case "start": {
        const phase = hunt.phase;
        if (phase.kind !== "collecting")
          return invalid("Return to collection before starting the opening.");
        const first =
          hunt.entries.find(
            (entry) => entry.id === phase.resumeEntryId && entry.result.kind === "unopened",
          ) ??
          hunt.entries.find((entry) => entry.result.kind === "unopened") ??
          hunt.entries[0];
        if (!first) return invalid("Collect at least one bonus before starting the opening.");
        next = { ...next, phase: { kind: "opening", currentEntryId: first.id } };
        break;
      }
      case "collect": {
        const phase = hunt.phase;
        if (phase.kind !== "opening")
          return invalid("Only an opening hunt can return to collection.");
        const current = hunt.entries.find(
          (entry) => entry.id === phase.currentEntryId && entry.result.kind === "unopened",
        );
        next = { ...next, phase: { kind: "collecting", resumeEntryId: current?.id ?? null } };
        break;
      }
      case "select":
        if (
          hunt.phase.kind !== "opening" ||
          !hunt.entries.some((entry) => entry.id === command.entryId)
        )
          return invalid("Choose a bonus from the opening queue.");
        next = { ...next, phase: { kind: "opening", currentEntryId: command.entryId } };
        break;
      case "payout": {
        const index = hunt.entries.findIndex((entry) => entry.id === command.entryId);
        if (hunt.phase.kind !== "opening" || index < 0)
          return invalid("Start opening and select a bonus before recording its payout.");
        const entries = hunt.entries.map((entry) =>
          entry.id === command.entryId
            ? {
                ...entry,
                result: { kind: "opened" as const, payoutUnits: command.payout, recordedAt: now },
              }
            : entry,
        );
        const nextEntry =
          entries.slice(index + 1).find((entry) => entry.result.kind === "unopened") ??
          entries.find((entry) => entry.result.kind === "unopened");
        next = {
          ...next,
          entries,
          lastResultEntryId: command.entryId,
          phase:
            hunt.entries[index]?.result.kind === "opened"
              ? hunt.phase
              : { kind: "opening", currentEntryId: nextEntry?.id ?? command.entryId },
        };
        break;
      }
      case "settings":
        next = {
          ...next,
          title: command.title,
          startTargetUnits: command.startTarget,
          fallbackExpectedX: command.fallbackExpectedX,
          entries: hunt.entries.map((entry) => ({
            ...entry,
            forecast:
              entry.forecast.kind === "history"
                ? entry.forecast
                : command.fallbackExpectedX === null
                  ? { kind: "unavailable" as const }
                  : { kind: "fallback" as const, expectedX: command.fallbackExpectedX },
          })),
        };
        break;
      case "finish":
        if (
          hunt.phase.kind !== "opening" ||
          hunt.entries.some((entry) => entry.result.kind === "unopened")
        )
          return invalid("Record every bonus payout, including zero returns, before finishing.");
        next = { ...next, phase: { kind: "completed", closedAt: now } };
        break;
      case "archive":
        next = { ...next, phase: { kind: "archived", closedAt: now } };
        break;
      case "reopen":
        if (BonusHunt.active(hunt)) return invalid("This hunt is already active.");
        next = { ...next, phase: { kind: "collecting", resumeEntryId: null } };
        break;
      case "rates":
        break;
    }
    const parsed = bonusHuntSchema.safeParse(next);
    return parsed.success
      ? LedgerResult.ok(parsed.data)
      : invalid(parsed.error.issues[0]?.message ?? "Hunt changes are invalid; nothing saved.");
  },
} as const;

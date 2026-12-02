import { z } from "zod";
import { BetMoney, LedgerDecimal, currencySchema } from "../bet-money.ts";
import { BonusHuntFormat } from "../display/bonus-hunt-format.ts";
import { LedgerResult } from "../ledger-result.ts";
import type { BonusHunt } from "./bonus-hunt.ts";
import { BonusHuntFx } from "./bonus-hunt-fx.ts";

/**
 * What a form is about to send: a bonus's stake in some currency, or a payout for one of the hunt's bonuses
 * (`GET /api/hunts/:id/preview`). The amount is the text typed so far, so it may not parse yet.
 */
export const bonusHuntPreviewInputSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("stake"), currency: currencySchema, amount: z.string().max(64) }),
  z.object({ kind: z.literal("payout"), entryId: z.uuid(), amount: z.string().max(64) }),
]);
export type BonusHuntPreviewInput = z.infer<typeof bonusHuntPreviewInputSchema>;

/** The typed amount valued with the hunt's saved rates, formatted for display; nothing is saved. */
export const bonusHuntPreviewSchema = z.object({
  /** The payout over the bonus's stake, or `—` until the payout parses; null for a stake. */
  multiplier: z.string().nullable(),
  /** The amount in the hunt's currency, or what happens when it is saved; null when no conversion applies. */
  conversion: z.string().nullable(),
});
export type BonusHuntPreview = z.infer<typeof bonusHuntPreviewSchema>;

/** A saved hunt rate from one currency into the hunt's (`BonusHuntFx.factor`). */
type HuntRate = InstanceType<typeof LedgerDecimal>;

const converted = (hunt: BonusHunt, units: number, factor: HuntRate) =>
  BonusHuntFormat.money(BetMoney.decimal(units).mul(factor).toString(), hunt.currency);

/** The dashboard's live stake and payout hints (`bonus-hunt-forms.tsx`, `bonus-hunt-opening.tsx`). */
export const BonusHuntPreview = {
  build(hunt: BonusHunt, input: BonusHuntPreviewInput): LedgerResult<BonusHuntPreview> {
    const amount = BetMoney.parse(input.amount.trim());
    if (input.kind === "stake") {
      if (input.currency === hunt.currency)
        return LedgerResult.ok({ multiplier: null, conversion: null });
      const factor = BonusHuntFx.factor(hunt, input.currency);
      return LedgerResult.ok({
        multiplier: null,
        conversion:
          amount.ok && factor
            ? `${converted(hunt, amount.value, factor)} · saved hunt rate`
            : `A reference rate will be loaded for ${input.currency} → ${hunt.currency} when saved.`,
      });
    }
    const entry = hunt.entries.find((row) => row.id === input.entryId);
    if (!entry)
      return LedgerResult.error(
        "not_found",
        "This bonus is no longer in the hunt. Reload the hunt; nothing was saved.",
      );
    const factor = BonusHuntFx.factor(hunt, entry.currency);
    return LedgerResult.ok({
      multiplier: BonusHuntFormat.multiplier(
        amount.ok ? new LedgerDecimal(amount.value).div(entry.stakeUnits).toFixed(4) : null,
      ),
      conversion:
        entry.currency === hunt.currency
          ? null
          : amount.ok && factor
            ? `${converted(hunt, amount.value, factor)} at the saved hunt rate`
            : `Payout will be valued in ${hunt.currency}.`,
    });
  },
} as const;

import type { GameCallReceipt } from "./game-call-pool";

/** The drum is a bounded illustration of an already committed draw, never a second source of randomness. */
export const GameCallWheel = {
  durationMs: 4800,
  layout(receipt: GameCallReceipt) {
    const total = receipt.candidates.length;
    const count = total < 8 ? Math.ceil(8 / total) * total : Math.min(24, total);
    const entries = Array.from(
      { length: count },
      (_, index) =>
        receipt.candidates[total < 8 ? index % total : Math.floor((index * total) / count)] ??
        receipt.winner,
    );
    let selected = entries.findIndex((entry) => entry.game.key === receipt.winner.game.key);
    if (selected < 0) {
      selected = Math.floor(count / 2);
      entries[selected] = receipt.winner;
    }
    const step = 360 / count;
    return {
      entries,
      selected,
      radius: 40 / Math.tan(Math.PI / count),
      rotation: 6 * 360 - selected * step,
    };
  },
} as const;

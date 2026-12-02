import { expect, it } from "bun:test";
import { GameCallWheel } from "./game-call-wheel";
import { gameCallReceiptSchema } from "./game-call-pool";

it("lands the committed winner at the front for single, small and full pools with bounded artwork", () => {
  for (const count of [1, 2, 8, 25, 500]) {
    const candidates = Array.from({ length: count }, (_, index) => ({
      game: { kind: "custom", key: `custom:game ${index}`, title: `Game ${index}` },
      supporters: 1,
      callers: [{ id: String(index + 1), name: `Viewer ${index}` }],
    }));
    const receipt = gameCallReceiptSchema.parse({
      operationId: crypto.randomUUID(),
      roundId: crypto.randomUUID(),
      channelId: "101",
      actorId: "101",
      expectedRevision: 1,
      revision: 2,
      drawnAt: "2026-09-23T12:00:00Z",
      coverage: { kind: "complete" },
      candidates,
      winner: candidates.at(-1),
    });
    const layout = GameCallWheel.layout(receipt);
    expect(layout.entries.length).toBeLessThanOrEqual(24);
    expect(layout.entries[layout.selected]?.game.key).toBe(receipt.winner.game.key);
    expect((layout.rotation + (layout.selected * 360) / layout.entries.length) % 360).toBeCloseTo(
      0,
    );
  }
});

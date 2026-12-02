import { expect, it } from "bun:test";
import { bonusHuntSchema } from "./bonus-hunt";
import { BonusHuntHistoryView } from "./bonus-hunt-history-view";

const now = "2026-11-10T12:00:00.000Z";
const opened = "00000000-0000-4000-8000-000000000001";
const hunt = (
  id: string,
  phase: { kind: "completed"; closedAt: string } | { kind: "collecting" },
) =>
  bonusHuntSchema.parse({
    id,
    profileId: "owner",
    title: `Hunt ${id.slice(-1)}`,
    currency: "USD",
    startTargetUnits: 1_000_000,
    fallbackExpectedX: "100",
    createdAt: now,
    updatedAt: now,
    revision: 2,
    phase,
    fx: { asOf: "2026-11-09", quotes: [] },
    entries: [
      {
        id: opened,
        game: { key: "g", source: "manual", title: "Game", provider: "P", imageUrl: null },
        currency: "USD",
        stakeUnits: 10_000,
        badge: { kind: "none" },
        note: "",
        collectedAt: now,
        result: { kind: "opened", payoutUnits: 1_500_000, recordedAt: now },
        forecast: { kind: "fallback", expectedX: "100" },
      },
    ],
  });

it("formats each saved hunt's status, progress and money for the history table", () => {
  const finished = hunt("00000000-0000-4000-8000-00000000000a", {
    kind: "completed",
    closedAt: now,
  });
  const active = hunt("00000000-0000-4000-8000-00000000000b", { kind: "collecting" });
  const view = BonusHuntHistoryView.build(
    { items: [active, finished], active, total: 13, page: 1 },
    true,
  );
  expect(view).toMatchObject({ activeId: active.id, total: 13, page: 1, pages: 2, canEdit: true });
  expect(view.items[1]).toEqual({
    id: finished.id,
    title: "Hunt a",
    date: "Nov 9, 2026",
    currency: "USD",
    status: "completed",
    opened: "1 / 1",
    startCost: "$100.00",
    winnings: "$150.00",
    pnl: "$50.00",
    pnlTone: "profit",
  });
  expect(view.items[0]?.status).toBe("collecting");
});

it("keeps one page for an empty history", () => {
  expect(
    BonusHuntHistoryView.build({ items: [], active: null, total: 0, page: 1 }, false),
  ).toMatchObject({ items: [], activeId: null, pages: 1, canEdit: false });
});

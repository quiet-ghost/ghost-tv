import { expect, it } from "bun:test";
import { GamePicker } from "./game-picker";
import { GameProvider } from "./game-provider";
import { GameWheel } from "./game-wheel";

const entries = [
  { slug: "big-time-gaming-bonanza", game: null },
  { slug: "hacksaw-le-bandit", game: null },
  { slug: "hacksaw-wanted-dead-or-a-wild", game: null },
  { slug: "wazdan-hot-777", game: null },
  { slug: "new-studio-new-slot", game: null },
];
const providers = ["Big Time Gaming", "Hacksaw", "VoltEnt (Wazdan)"].map(GameProvider.fromName);

it("groups the full index by multi-word providers and verified aliases, retaining unclassified games", () => {
  const pool = GamePicker.pool(entries, providers, null);
  expect(pool.games.map((game) => game.providerName)).toEqual([
    "Big Time Gaming",
    "Hacksaw",
    "Hacksaw",
    "VoltEnt (Wazdan)",
    "Unclassified",
  ]);
  const chosen = GamePicker.filter(pool, {
    kind: "providers",
    keys: ["provider:Hacksaw", "provider:VoltEnt (Wazdan)"],
  });
  expect(chosen.ok).toBe(true);
  if (!chosen.ok) throw new Error(chosen.error.message);
  expect(chosen.value.map((game) => game.slug)).toEqual([
    "hacksaw-le-bandit",
    "hacksaw-wanted-dead-or-a-wild",
    "wazdan-hot-777",
  ]);
  expect(GamePicker.filter(pool, { kind: "all" })).toMatchObject({ ok: true, value: pool.games });
});

it("can select a game beyond the first catalog page, using a unique readable wheel sample", () => {
  const pool = GamePicker.pool(
    Array.from({ length: 125 }, (_, index) => ({
      slug: `hacksaw-game-${String(index).padStart(3, "0")}`,
      game: null,
    })),
    providers,
    null,
  );
  let reads = 0;
  const picked = GamePicker.draw(
    pool,
    { kind: "all" },
    24,
    () => (reads++ === 0 ? 124 : 0),
    "00000000-0000-4000-8000-000000000001",
  );
  expect(picked.ok).toBe(true);
  if (!picked.ok) throw new Error(picked.error.message);
  expect(picked.value.entries).toHaveLength(24);
  expect(new Set(picked.value.entries.map((game) => game.slug)).size).toBe(24);
  expect(picked.value.entries[picked.value.winnerIndex]?.slug).toBe("hacksaw-game-124");
  expect(picked.value.eligibleCount).toBe(125);
});

it("rejects the biased tail of a random word instead of favoring particular games", () => {
  let reads = 0;
  expect(GamePicker.randomIndex(3, () => (reads++ === 0 ? 4_294_967_295 : 2))).toBe(2);
  expect(reads).toBe(2);
});

it("lands the selected segment under the fixed top pointer for every wheel size and starting angle", () => {
  for (const size of [1, 2, 12, 24])
    for (let winner = 0; winner < size; winner += 1) {
      for (const from of [0, 123.4, 359.9]) {
        const end = GameWheel.landing(from, size, winner, 6, 0.5);
        expect(end - from).toBeGreaterThanOrEqual(2160);
        expect(GameWheel.segmentAt(end, size)).toBe(winner);
        expect(GameWheel.position(from, end, 0)).toBe(from);
        expect(GameWheel.position(from, end, 1)).toBe(end);
      }
    }
  expect(GameWheel.landing(0, 4, 0, 6, 0.5)).toBe(2475);
});

import { z } from "zod";
import { LedgerDecimal } from "../bet-money.ts";
import { GameTemperature } from "./game-temperature.ts";
import type { LedgerReport } from "./ledger-report.ts";

type GameRow = LedgerReport["games"][number];

/** The game table's sortable columns, as the dashboard's game performance table. */
export const gameTableColumnSchema = z.enum([
  "game",
  "bets",
  "wagered",
  "pnl",
  "rtp",
  "lastPlayed",
]);
export type GameTableColumn = z.infer<typeof gameTableColumnSchema>;

/** Rows a form filter keeps: every game, or one historical form. */
export const gameTableFormSchema = z.enum([
  "all",
  "hot",
  "cold",
  "break-even",
  "small-sample",
  "unsettled",
]);
export type GameTableForm = z.infer<typeof gameTableFormSchema>;

/** Each column's position of a row in ascending order, so clients order rows without comparing money. */
export type GameTableRanks = Record<GameTableColumn, number>;

const byText = (a: string, b: string) => a.localeCompare(b, "en", { sensitivity: "base" });

const ascending = {
  game: (a, b) => byText(a.game, b.game) || byText(a.provider, b.provider),
  bets: (a, b) => a.betCount - b.betCount,
  wagered: (a, b) => new LedgerDecimal(a.wagered).comparedTo(b.wagered),
  pnl: (a, b) => new LedgerDecimal(a.pnl).comparedTo(b.pnl),
  // Unsettled games (no RTP) sort below every observed RTP, as the dashboard does.
  rtp: (a, b) => (a.rtp ?? -1) - (b.rtp ?? -1),
  lastPlayed: (a, b) => byText(a.lastPlayed, b.lastPlayed),
} satisfies Record<GameTableColumn, (a: GameRow, b: GameRow) => number>;

/** Leading formula characters are neutralised so spreadsheets do not run a game title. */
const safeTitle = (value: string) => (/^\s*[=+\-@]/.test(value) ? `'${value}` : value);

const csvField = (value: string) =>
  /[",\r\n]/.test(value) ? `"${value.replaceAll('"', '""')}"` : value;

export const GameTable = {
  /** Every row's ascending position per column, in the rows' given order. */
  ranks(games: readonly GameRow[]): GameTableRanks[] {
    const ranks: GameTableRanks[] = games.map(() => ({
      game: 0,
      bets: 0,
      wagered: 0,
      pnl: 0,
      rtp: 0,
      lastPlayed: 0,
    }));
    const indexed = games.map((game, index) => ({ game, index }));
    for (const column of gameTableColumnSchema.options) {
      indexed
        .toSorted((a, b) => ascending[column](a.game, b.game) || a.index - b.index)
        .forEach(({ index }, position) => {
          const rank = ranks[index];
          if (rank) rank[column] = position;
        });
    }
    return ranks;
  },
  /** The rows a form filter keeps, sorted by `column`; ties keep the report's order. */
  select(
    games: readonly GameRow[],
    form: GameTableForm,
    column: GameTableColumn,
    direction: "asc" | "desc",
  ): GameRow[] {
    const sign = direction === "asc" ? 1 : -1;
    return games
      .map((game, index) => ({ game, index }))
      .filter(({ game }) => form === "all" || GameTemperature.classify(game) === form)
      .toSorted((a, b) => sign * ascending[column](a.game, b.game) || a.index - b.index)
      .map(({ game }) => game);
  },
  /** The dashboard's game export: exact decimal amounts, one row per game. */
  csv(games: readonly GameRow[], valuation: LedgerReport["valuation"]): string {
    const header = [
      "Game",
      "Provider",
      "Currency",
      "Valuation",
      "Completed Bets",
      "Wagered",
      "Returned",
      "Gaming PnL",
      "Observed RTP %",
      "Last Played (Export Time)",
    ];
    const rows = games.map((game) => [
      safeTitle(game.game),
      safeTitle(game.provider),
      valuation.currency,
      valuation.kind,
      String(game.betCount),
      game.wagered,
      game.returned,
      game.pnl,
      game.rtp === null ? "" : String(game.rtp),
      game.lastPlayed,
    ]);
    return [header, ...rows].map((row) => row.map(csvField).join(",")).join("\r\n") + "\r\n";
  },
} as const;

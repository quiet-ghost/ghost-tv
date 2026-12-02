import Papa from "papaparse";
import { z } from "zod";
import { BetMoney, LedgerDecimal } from "../bet-money";
import { BetRecord, betRecordSchema } from "./bet-record";
import { LedgerResult } from "../ledger-result";

const columns = [
  "ID",
  "Game",
  "Provider",
  "Amount",
  "Multiplier",
  "Payout",
  "Currency",
  "Status",
  "Created At",
  "Updated At",
];
const sourceRowSchema = z.object({
  ID: z.string().min(1),
  Game: z.string().min(1),
  Provider: z.string().min(1),
  Amount: z.string(),
  Multiplier: z.string().regex(/^\d+(?:\.\d+)?$/),
  Payout: z.string(),
  Currency: z.string(),
  Status: z.string(),
  "Created At": z.string().regex(/^\d{4}\/\d{2}\/\d{2} \d{2}:\d{2}:\d{2}$/),
  "Updated At": z.string().regex(/^\d{4}\/\d{2}\/\d{2} \d{2}:\d{2}:\d{2}$/),
});

/** The parser accepts Rainbet CSV bytes decoded as UTF-8, including .txt exports. */
export type ParsedImport = {
  readonly bets: readonly BetRecord[];
  readonly duplicateRows: number;
};

/** Parses the entire file before callers may mutate a ledger. */
export const RainbetCsv = {
  maxBytes: 20 * 1024 * 1024,
  parse(text: string): LedgerResult<ParsedImport> {
    if (new TextEncoder().encode(text).byteLength > RainbetCsv.maxBytes) {
      return LedgerResult.error(
        "invalid_input",
        "This export exceeds 20 MiB. Export a smaller date range; existing history is preserved.",
      );
    }
    const parsed = Papa.parse<string[]>(text, {
      delimiter: ",",
      skipEmptyLines: "greedy",
      dynamicTyping: false,
    });
    const firstError = parsed.errors[0];
    if (firstError) {
      return LedgerResult.error(
        "invalid_input",
        `CSV could not be read: ${firstError.message} Export the bets page again. Existing history is preserved.`,
      );
    }
    const [header, ...rows] = parsed.data;
    if (
      !header ||
      header.length !== columns.length ||
      new Set(header).size !== columns.length ||
      columns.some((column) => !header.includes(column))
    ) {
      return LedgerResult.error(
        "invalid_input",
        `Expected the Rainbet bets export columns: ${columns.join(", ")}. Choose the original CSV or .txt export.`,
      );
    }
    if (rows.length === 0 || rows.length > 200_000) {
      return LedgerResult.error(
        "invalid_input",
        "Import needs 1–200,000 bet rows. Choose a nonempty export within that limit.",
      );
    }
    const bets = new Map<string, BetRecord>();
    let duplicateRows = 0;
    for (const [index, cells] of rows.entries()) {
      const rowNumber = index + 2;
      if (cells.length !== header.length) {
        return LedgerResult.error(
          "invalid_input",
          `CSV record ${rowNumber} has ${cells.length} fields; expected ${header.length}. No records were imported.`,
        );
      }
      const row = sourceRowSchema.safeParse(
        Object.fromEntries(header.map((column, cellIndex) => [column, cells[cellIndex]])),
      );
      if (!row.success) {
        const issue = row.error.issues[0];
        return LedgerResult.error(
          "invalid_input",
          `CSV record ${rowNumber}: ${issue?.path.join(".") ?? "record"} ${issue?.message ?? "is invalid"}. No records were imported.`,
        );
      }
      const amount = BetMoney.parse(row.data.Amount);
      const payout = BetMoney.parse(row.data.Payout);
      if (!amount.ok)
        return LedgerResult.error(
          "invalid_input",
          `CSV record ${rowNumber}, Amount: ${amount.error.message}`,
        );
      if (!payout.ok)
        return LedgerResult.error(
          "invalid_input",
          `CSV record ${rowNumber}, Payout: ${payout.error.message}`,
        );
      const bet = betRecordSchema.safeParse({
        id: row.data.ID,
        game: row.data.Game,
        provider: row.data.Provider,
        amountUnits: amount.value,
        payoutUnits: payout.value,
        multiplier: new LedgerDecimal(row.data.Multiplier).toFixed(),
        currency: row.data.Currency,
        status: row.data.Status,
        createdAt: row.data["Created At"].replaceAll("/", "-"),
        updatedAt: row.data["Updated At"].replaceAll("/", "-"),
      });
      if (!bet.success) {
        const issue = bet.error.issues[0];
        return LedgerResult.error(
          "invalid_input",
          `CSV record ${rowNumber}: ${issue?.path.join(".") ?? "record"} ${issue?.message ?? "is invalid"}. No records were imported.`,
        );
      }
      const previous = bets.get(bet.data.id);
      if (previous && !BetRecord.equals(previous, bet.data)) {
        return LedgerResult.error(
          "import_conflict",
          `CSV record ${rowNumber} repeats a bet ID with different values. Export one consistent date range before importing; existing history is preserved.`,
        );
      }
      if (previous) duplicateRows += 1;
      else bets.set(bet.data.id, bet.data);
    }
    return LedgerResult.ok({ bets: [...bets.values()], duplicateRows });
  },
} as const;

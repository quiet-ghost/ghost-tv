import { z } from "zod";
import { ledgerReportSchema } from "../ledger/ledger-report";

/** Imported-game evidence is presented in native currencies, separately from bonus-only history. */
export const bonusGameContextSchema = z.object({ reports: z.array(ledgerReportSchema) });

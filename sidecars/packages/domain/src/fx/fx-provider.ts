import { z } from "zod";
import type { Currency } from "../bet-money";

/** Keep existing BCRA valuations stable; MXN and PHP use ECB because BCRA does not quote them. */
export const FxProvider = {
  schema: z.enum(["BCRA", "ECB"]),
  forCurrency(currency: Currency): "BCRA" | "ECB" {
    return currency === "MXN" || currency === "PHP" ? "ECB" : "BCRA";
  },
} as const;
export type FxProvider = z.infer<typeof FxProvider.schema>;

import { z } from "zod";

/** Stable error codes cross HTTP boundaries without exposing exception details. */
export const ledgerFailureSchema = z.object({
  code: z.enum([
    "invalid_input",
    "import_conflict",
    "storage_unavailable",
    "fx_unavailable",
    "missing_rates",
    "access_denied",
    "request_failed",
    "not_found",
    "hunt_conflict",
    "catalog_unavailable",
    "overlay_conflict",
    "overlay_link_invalid",
    "overlay_key_unavailable",
    "game_call_conflict",
    "giveaway_conflict",
    "chat_conflict",
    "twitch_rate_limited",
    "owner_conflict",
  ]),
  message: z.string(),
});

/** Expected import, storage, and reference-rate failures are values. */
export type LedgerFailure = Readonly<z.infer<typeof ledgerFailureSchema>>;

/** Callers must handle failure before accessing a ledger result. */
export type LedgerResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: LedgerFailure };

/** Shared constructors keep expected failures out of the exception channel. */
export const LedgerResult = {
  ok<T>(value: T): LedgerResult<T> {
    return { ok: true, value };
  },
  error<T = never>(code: LedgerFailure["code"], message: string): LedgerResult<T> {
    return { ok: false, error: { code, message } };
  },
} as const;

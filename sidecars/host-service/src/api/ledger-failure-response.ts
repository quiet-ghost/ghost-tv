import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";

const statuses = {
  invalid_input: 400,
  import_conflict: 409,
  storage_unavailable: 503,
  fx_unavailable: 502,
  missing_rates: 422,
  access_denied: 403,
  request_failed: 500,
  not_found: 404,
  hunt_conflict: 409,
  catalog_unavailable: 502,
  overlay_conflict: 409,
  overlay_link_invalid: 401,
  overlay_key_unavailable: 503,
  game_call_conflict: 409,
  giveaway_conflict: 409,
  chat_conflict: 409,
  twitch_rate_limited: 429,
  owner_conflict: 409,
} as const;

/** Every domain failure has an explicit HTTP status; private causes never cross this boundary. */
export function ledgerFailureResponse(error: LedgerFailure): Response {
  return Response.json({ error }, { status: statuses[error.code] });
}

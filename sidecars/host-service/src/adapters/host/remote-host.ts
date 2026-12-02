import { hostPairingResultSchema } from "@ghost-stream/domain/host/host-workspaces.ts";
import type { RemoteHost } from "@ghost-stream/domain/host/host-workspaces.ts";
import { LedgerResult, ledgerFailureSchema } from "@ghost-stream/domain/ledger-result.ts";
import { z } from "zod";

const failureBody = z.object({ error: ledgerFailureSchema });

/** Calls another install's remote listener over its tunnel URL. Tokens and sessions never appear in errors. */
export function createRemoteHost(
  fetcher: (request: Request) => Promise<Response> = fetch,
): RemoteHost {
  return {
    async pair(origin, code, accessToken) {
      try {
        const response = await fetcher(
          new Request(`${origin}/api/pairing`, {
            method: "POST",
            redirect: "error",
            signal: AbortSignal.timeout(20_000),
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ code, accessToken }),
          }),
        );
        const body = await response.json().catch(() => null);
        if (response.ok) {
          const parsed = hostPairingResultSchema.safeParse(body);
          if (parsed.success) return LedgerResult.ok(parsed.data);
        } else {
          // The host explains refusals (a used or expired invite, its own owner); pass them on.
          const refused = failureBody.safeParse(body);
          if (refused.success)
            return LedgerResult.error(refused.data.error.code, refused.data.error.message);
        }
        return LedgerResult.error(
          "request_failed",
          "The host answered with something that is not a ghost-stream pairing. Check the invite link; nothing was joined.",
        );
      } catch {
        return LedgerResult.error(
          "request_failed",
          "Could not reach the host. It may have stopped hosting; ask them to check, then paste the invite again. Nothing was joined.",
        );
      }
    },
    async signOut(origin, session) {
      try {
        const response = await fetcher(
          new Request(`${origin}/api/session`, {
            method: "DELETE",
            redirect: "error",
            signal: AbortSignal.timeout(10_000),
            headers: { Authorization: `Bearer ${session}` },
          }),
        );
        return response.ok
          ? LedgerResult.ok(undefined)
          : LedgerResult.error(
              "request_failed",
              "The host did not confirm signing this device out.",
            );
      } catch {
        return LedgerResult.error(
          "request_failed",
          "The host could not be reached to sign this device out.",
        );
      }
    },
  };
}

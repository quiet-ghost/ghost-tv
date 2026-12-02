import { Hono } from "hono";
import type { HostPairing } from "@ghost-stream/domain/host/host-pairing.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createPairingApi, memberSessionSecret } from "../api/host/pairing-api";
import type { createLedgerApi } from "../api/ledger-api";
import { ledgerFailureResponse } from "../api/ledger-failure-response";

/**
 * Resolves remote-listener requests to the session's member. Trust comes from the listener alone: address and Host
 * are visitor-controlled through the tunnel, and this resolver never yields the owner.
 */
export function memberActorResolver(pairing: HostPairing) {
  return async (request: Request): Promise<LedgerResult<LedgerActor>> => {
    const actor = await pairing.resolve(memberSessionSecret(request));
    if (actor.ok && actor.value.role === "owner")
      return LedgerResult.error("access_denied", "The remote listener serves paired members only.");
    return actor;
  };
}

const invitePage = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>ghost-stream invite</title><style>body{font:16px system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem;color:#e0def4;background:#191724}</style></head>
<body><h1>ghost-stream invite</h1>
<p>Open this link in the ghost-stream app: <strong>Workspaces → Add</strong>, then paste the link. You will sign in with Twitch to prove who you are.</p>
<p>The invite works once and expires 15 minutes after it was created.</p></body></html>`;

/**
 * The tunnel target: invite redemption and the device's session, then the ledger API acting as the session's member
 * (built with `memberActorResolver`). No dashboard assets, owner routes or connect links are served here.
 */
export function createRemoteApp(
  pairing: HostPairing,
  memberLedgerApi: ReturnType<typeof createLedgerApi>,
) {
  const app = new Hono();
  app.route("/", createPairingApi(pairing));
  // Invite links open here in a browser; the code is not echoed back.
  app.get("/invite/:code", (context) =>
    context.html(invitePage, 200, {
      "Cache-Control": "no-store",
      "Referrer-Policy": "no-referrer",
      "Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline'",
    }),
  );
  app.route("/", memberLedgerApi);
  app.all("*", () =>
    ledgerFailureResponse({
      code: "not_found",
      message:
        "The remote listener serves the ghost-stream API only. Open invites in the ghost-stream app.",
    }),
  );
  return app;
}

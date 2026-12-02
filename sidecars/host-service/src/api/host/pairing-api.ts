import { Hono } from "hono";
import { bodyLimit } from "hono/body-limit";
import { z } from "zod";
import type { HostPairing } from "@ghost-stream/domain/host/host-pairing.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

const pairingRequest = z.object({
  code: z.string().max(64),
  accessToken: z.string().max(2048),
});

/** The member session secret from `Authorization: Bearer`; remote clients never use cookies. */
export const memberSessionSecret = (request: Request) =>
  /^Bearer ([a-f0-9]{64})$/.exec(request.headers.get("Authorization") ?? "")?.[1] ?? null;

/**
 * Remote-listener routes that precede the ledger API: redeeming an invite (the only unauthenticated write), and the
 * calling device's own session.
 */
export function createPairingApi(pairing: HostPairing) {
  const app = new Hono();
  app.use("/api/pairing", async (context, next) => {
    context.header("Cache-Control", "no-store");
    await next();
  });
  app.use("/api/session", async (context, next) => {
    context.header("Cache-Control", "no-store");
    await next();
  });

  app.post(
    "/api/pairing",
    bodyLimit({
      maxSize: 4096,
      onError: () =>
        ledgerFailureResponse({ code: "invalid_input", message: "Pairing request is too large." }),
    }),
    async (context) => {
      const body = pairingRequest.safeParse(await context.req.json().catch(() => null));
      if (!body.success)
        return ledgerFailureResponse({
          code: "invalid_input",
          message:
            "Send the invite code and a Twitch token proving your identity. Nothing was paired.",
        });
      const paired = await pairing.redeem(body.data.code, body.data.accessToken);
      return paired.ok
        ? Response.json(paired.value, { status: 201 })
        : ledgerFailureResponse(paired.error);
    },
  );

  app.get("/api/session", async (context) => {
    const actor = await pairing.resolve(memberSessionSecret(context.req.raw));
    return actor.ok ? Response.json(actor.value) : ledgerFailureResponse(actor.error);
  });

  /** Signs this device out; other devices of the same member stay paired. */
  app.delete("/api/session", async (context) => {
    const secret = memberSessionSecret(context.req.raw);
    if (!secret)
      return ledgerFailureResponse({
        code: "access_denied",
        message: "This request has no member session, so no device was signed out.",
      });
    const ended = await pairing.signOut(secret);
    return ended.ok ? Response.json({ signedOut: true }) : ledgerFailureResponse(ended.error);
  });

  return app;
}

import { Hono } from "hono";
import type { HostSignInStatus, HostSignOut } from "@ghost-stream/domain/host/host-sign-in.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** The owner's Device Code sign-in; null when no public Twitch client is configured. */
export type OwnerSignIn = {
  start(): Promise<LedgerResult<HostSignInStatus>>;
  status(): Promise<LedgerResult<HostSignInStatus>>;
  /** Forgets the owner's tokens, stops the owner's Twitch work and revokes the tokens with Twitch. */
  signOut(): Promise<LedgerResult<HostSignOut>>;
};

const notConfigured = LedgerResult.error<never>(
  "storage_unavailable",
  "Twitch sign-in is not configured for this service. Set GHOST_STREAM_TWITCH_CLIENT_ID to a public Twitch client ID and restart; nothing was changed.",
);

const respond = (result: LedgerResult<HostSignInStatus | HostSignOut>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);

/** Owner-only: establishes or refreshes the install's owner (checkout runs and the standalone service alike). */
export function createOwnerSignInApi(signIn: OwnerSignIn | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Only the install's owner can sign the owner in or out. Nothing was changed.",
      });
    await next();
  });
  app.get("/", async () => respond(signIn ? await signIn.status() : notConfigured));
  app.post("/", async () => respond(signIn ? await signIn.start() : notConfigured));
  app.delete("/", async () => respond(signIn ? await signIn.signOut() : notConfigured));
  return app;
}

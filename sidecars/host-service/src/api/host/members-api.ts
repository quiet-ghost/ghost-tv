import { Hono } from "hono";
import { z } from "zod";
import { HostMembers } from "@ghost-stream/domain/host/host-members.ts";
import type { HostMemberStore } from "@ghost-stream/domain/host/host-members.ts";
import type { HostPairing } from "@ghost-stream/domain/host/host-pairing.ts";
import { toolGrantsSchema } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

const grantChange = z.object({
  revision: z.number().int().nonnegative(),
  grants: toolGrantsSchema,
});
const revocation = z.object({ revision: z.number().int().nonnegative() });
const inviteRequest = z.object({ grants: toolGrantsSchema });

const invalid = (message: string) => ledgerFailureResponse({ code: "invalid_input", message });

/**
 * Paired-member management for the owner and holders of `pairings.manage`: invites, grant changes and revocation.
 * Revoking a member deletes their remote sessions in the same statement.
 */
export function createMembersApi(
  members: HostMemberStore | null,
  pairing: HostPairing | null = null,
  /** The public invite link for a code, or null while the host is not reachable remotely. */
  inviteUrl: (code: string) => string | null = () => null,
) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  const unavailable = LedgerResult.error<never>(
    "storage_unavailable",
    "Paired members are not available in this service. Nothing was changed.",
  );

  app.use("*", async (context, next) => {
    if (!LedgerActor.can(context.get("actor"), "pairings.manage"))
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "Managing pairings needs the pairings.manage grant. Ask the owner; nothing was changed.",
      });
    await next();
  });

  app.get("/", () => {
    const result = members ? members.list() : unavailable;
    return result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);
  });

  const noPairingFailure = {
    code: "storage_unavailable",
    message:
      "Invites need the standalone service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID). Nothing was changed.",
  } as const;
  const noPairing = LedgerResult.error<never>(noPairingFailure.code, noPairingFailure.message);
  app.get("/invites", () => {
    const result = pairing ? pairing.invites() : noPairing;
    return result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/invites", async (context) => {
    const body = inviteRequest.safeParse(await context.req.json().catch(() => null));
    if (!body.success) return invalid("Send the list of tools the invite grants.");
    if (!pairing) return ledgerFailureResponse(noPairingFailure);
    const created = await pairing.createInvite(context.get("actor"), body.data.grants);
    if (!created.ok) return ledgerFailureResponse(created.error);
    // The code is returned once; only its digest is kept.
    return Response.json({ ...created.value, url: inviteUrl(created.value.code) }, { status: 201 });
  });
  app.delete("/invites/:id", (context) => {
    const result = pairing ? pairing.cancelInvite(context.req.param("id")) : noPairing;
    return result.ok
      ? Response.json({ cancelled: context.req.param("id") })
      : ledgerFailureResponse(result.error);
  });

  const target = (userId: string) => {
    const id = twitchUserIdSchema.safeParse(userId);
    if (!id.success) return LedgerResult.error<never>("invalid_input", "Choose a valid member.");
    if (!members) return unavailable;
    const current = members.read(id.data);
    if (!current.ok) return current;
    return current.value
      ? LedgerResult.ok({ store: members, member: current.value })
      : LedgerResult.error<never>(
          "not_found",
          "This member is not paired. Reload the members list.",
        );
  };

  app.put("/:userId", async (context) => {
    const body = grantChange.safeParse(await context.req.json().catch(() => null));
    if (!body.success)
      return invalid("Send the member's current revision and a list of known grants.");
    const found = target(context.req.param("userId"));
    if (!found.ok) return ledgerFailureResponse(found.error);
    const allowed = HostMembers.authorize(
      context.get("actor"),
      found.value.member,
      body.data.grants,
    );
    if (!allowed.ok) return ledgerFailureResponse(allowed.error);
    const updated = found.value.store.updateGrants(
      found.value.member.userId,
      body.data.revision,
      body.data.grants,
    );
    return updated.ok ? Response.json(updated.value) : ledgerFailureResponse(updated.error);
  });

  app.delete("/:userId", async (context) => {
    const body = revocation.safeParse(await context.req.json().catch(() => null));
    if (!body.success) return invalid("Send the member's current revision.");
    const found = target(context.req.param("userId"));
    if (!found.ok) return ledgerFailureResponse(found.error);
    const allowed = HostMembers.authorize(context.get("actor"), found.value.member, null);
    if (!allowed.ok) return ledgerFailureResponse(allowed.error);
    const revoked = found.value.store.revoke(found.value.member.userId, body.data.revision);
    return revoked.ok
      ? Response.json({ revoked: found.value.member.userId })
      : ledgerFailureResponse(revoked.error);
  });

  return app;
}

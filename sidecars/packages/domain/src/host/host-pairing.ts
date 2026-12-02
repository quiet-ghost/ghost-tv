import { z } from "zod";
import { LedgerActor } from "../ledger-profile.ts";
import { LedgerResult } from "../ledger-result.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import type { TwitchTokenIdentity, TwitchUserId } from "../twitch/auth/twitch-identity.ts";
import type { HostMember, HostMemberStore } from "./host-members.ts";
import type { HostOwnerStore } from "./host-owner.ts";
import { ToolGrants, toolGrantsSchema } from "./tool-grants.ts";

/** Pairing bounds (specs/standalone-host.md, Pairing). */
export const hostPairingLimits = {
  inviteLifetimeMs: 15 * 60_000,
  pendingInvites: 20,
  /** A session unused for this long expires; each use within it extends it. */
  sessionIdleMs: 30 * 24 * 60 * 60_000,
  /** Last-use writes are coalesced to at most one per session per interval. */
  sessionTouchMs: 60 * 60_000,
  /** Devices per member; pairing another device drops the least recently used session. */
  sessionsPerMember: 8,
} as const;

export const hostInviteSchema = z.object({
  id: z.uuid(),
  grants: toolGrantsSchema,
  createdBy: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("owner") }),
    z.object({ kind: z.literal("member"), userId: twitchUserIdSchema }),
  ]),
  createdAt: z.iso.datetime(),
  expiresAt: z.iso.datetime(),
});
/** A pending single-use invite. Its code is shown once at creation and stored only as a digest. */
export type HostInvite = z.infer<typeof hostInviteSchema>;

/** A newly created invite: the only time its code is available. */
export type HostInviteCreated = HostInvite & { readonly code: string };

/** What a paired device receives: its session secret (shown once) and the member it acts as. */
export type HostPairingResult = {
  readonly session: string;
  readonly member: HostMember;
  readonly host: { readonly userId: TwitchUserId; readonly login: string };
};

export type HostPairingStore = {
  /** Adds an invite after dropping expired ones; `owner_conflict` at the pending-invite limit. */
  addInvite(invite: HostInvite, codeDigest: string, now: number): LedgerResult<void>;
  /** Unexpired invites, oldest first. */
  invites(now: number): LedgerResult<readonly HostInvite[]>;
  cancelInvite(id: string): LedgerResult<void>;
  findInvite(codeDigest: string, now: number): LedgerResult<HostInvite | null>;
  /**
   * One transaction: consumes the unexpired invite, pairs `member` unless that user is already paired (their grants
   * then stay unchanged), and opens a session. `access_denied` when the invite is gone.
   */
  redeem(input: {
    readonly codeDigest: string;
    readonly now: number;
    readonly member: HostMember;
    readonly sessionDigest: string;
  }): LedgerResult<HostMember>;
  /** The session's member, or null for an unknown or idle-expired session; extends a live session. */
  session(digest: string, now: number): LedgerResult<TwitchUserId | null>;
  endSession(digest: string): LedgerResult<void>;
};

/** Validates the invitee's proof token and revokes it afterwards; never stores it. */
export type HostIdentityProof = {
  validate(accessToken: string): Promise<LedgerResult<TwitchTokenIdentity>>;
  revoke(accessToken: string): Promise<LedgerResult<void>>;
};

const inviteCodePattern = /^[a-f0-9]{32}$/;
const sessionPattern = /^[a-f0-9]{64}$/;
const randomHex = (bytes: number) =>
  Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
const digest = async (value: string) =>
  Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value))),
    (byte) => byte.toString(16).padStart(2, "0"),
  ).join("");

const inviteGone = () =>
  LedgerResult.error<never>(
    "access_denied",
    "This invite was already used, cancelled or has expired (invites last 15 minutes). Ask for a new invite; nothing was paired.",
  );
const sessionDenied = () =>
  LedgerResult.error<never>(
    "access_denied",
    "This device is not paired with this host, or its pairing was revoked or expired. Ask the owner for a new invite.",
  );

/**
 * Invites, identity proof and member sessions for the remote listener. Trust in a session comes from the listener it
 * arrives on; resolving one never yields the owner.
 */
export function createHostPairing(dependencies: {
  readonly store: HostPairingStore;
  readonly members: HostMemberStore;
  readonly owner: HostOwnerStore;
  readonly proof: HostIdentityProof;
  readonly now: () => Date;
}) {
  const { store, members, owner, proof, now } = dependencies;

  async function pair(
    invite: HostInvite,
    codeDigest: string,
    identity: TwitchTokenIdentity,
  ): Promise<LedgerResult<HostPairingResult>> {
    const host = owner.read();
    if (!host.ok) return host;
    if (!host.value)
      return LedgerResult.error(
        "access_denied",
        "This host has no owner yet, so it cannot pair members. Nothing was paired.",
      );
    if (host.value.userId === identity.userId)
      return LedgerResult.error(
        "invalid_input",
        "This Twitch account owns the host; the owner does not pair with their own install. The invite is still valid.",
      );
    const session = randomHex(32);
    const at = now();
    const member = store.redeem({
      codeDigest,
      now: at.getTime(),
      sessionDigest: await digest(session),
      member: {
        userId: identity.userId,
        login: identity.login,
        grants: invite.grants,
        revision: 0,
        pairedAt: at.toISOString(),
      },
    });
    if (!member.ok) return member;
    return LedgerResult.ok({
      session,
      member: member.value,
      host: { userId: host.value.userId, login: host.value.login },
    });
  }

  return {
    /** Creators can hand out only grants they hold; the owner holds all. */
    async createInvite(
      actor: LedgerActor,
      grants: ToolGrants,
    ): Promise<LedgerResult<HostInviteCreated>> {
      if (!LedgerActor.can(actor, "pairings.manage"))
        return LedgerResult.error(
          "access_denied",
          "Inviting members needs the pairings.manage grant. Ask the owner; no invite was created.",
        );
      if (grants.length === 0)
        return LedgerResult.error(
          "invalid_input",
          "Choose at least one tool for the invite. No invite was created.",
        );
      if (actor.role === "member" && !ToolGrants.delegable(actor.grants, grants))
        return LedgerResult.error(
          "access_denied",
          "You can only invite with grants you hold yourself. No invite was created.",
        );
      const host = owner.read();
      if (!host.ok) return host;
      if (!host.value)
        return LedgerResult.error(
          "invalid_input",
          "Sign in with Twitch as this install's owner before inviting members. No invite was created.",
        );
      const code = randomHex(16);
      const at = now().getTime();
      const invite: HostInvite = {
        id: crypto.randomUUID(),
        grants,
        createdBy:
          actor.role === "owner" ? { kind: "owner" } : { kind: "member", userId: actor.userId },
        createdAt: new Date(at).toISOString(),
        expiresAt: new Date(at + hostPairingLimits.inviteLifetimeMs).toISOString(),
      };
      const added = store.addInvite(invite, await digest(code), at);
      return added.ok ? LedgerResult.ok({ ...invite, code }) : added;
    },
    invites: () => store.invites(now().getTime()),
    cancelInvite: (id: string) => store.cancelInvite(id),
    /**
     * Pairs the token's verified Twitch user. The invite is checked before Twitch is contacted, and a token that
     * reached Twitch is always revoked afterwards, whatever the outcome.
     */
    async redeem(code: string, accessToken: string): Promise<LedgerResult<HostPairingResult>> {
      if (!inviteCodePattern.test(code)) return inviteGone();
      const codeDigest = await digest(code);
      const invite = store.findInvite(codeDigest, now().getTime());
      if (!invite.ok) return invite;
      if (!invite.value) return inviteGone();
      const identity = await proof.validate(accessToken);
      if (!identity.ok) return identity;
      try {
        return await pair(invite.value, codeDigest, identity.value);
      } finally {
        const revoked = await proof.revoke(accessToken);
        if (!revoked.ok) console.warn("host_pairing_proof_revoke_failed");
      }
    },
    /** The member for a remote-listener session; revoked or expired pairings fail closed. */
    async resolve(secret: string | null): Promise<LedgerResult<LedgerActor>> {
      if (!secret || !sessionPattern.test(secret)) return sessionDenied();
      const userId = store.session(await digest(secret), now().getTime());
      if (!userId.ok) return userId;
      if (!userId.value) return sessionDenied();
      const member = members.read(userId.value);
      if (!member.ok) return member;
      return member.value
        ? LedgerResult.ok(LedgerActor.member(member.value.userId, member.value.grants))
        : sessionDenied();
    },
    async signOut(secret: string): Promise<LedgerResult<void>> {
      if (!sessionPattern.test(secret)) return sessionDenied();
      return store.endSession(await digest(secret));
    },
  };
}

export type HostPairing = ReturnType<typeof createHostPairing>;

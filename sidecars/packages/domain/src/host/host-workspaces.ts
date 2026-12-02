import { z } from "zod";
import { LedgerResult } from "../ledger-result.ts";
import type { TwitchDeviceAuthSource } from "../twitch/auth/twitch-device-auth.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import { toolGrantsSchema } from "./tool-grants.ts";

/** Encrypts small secrets at rest under the OS-keyring key; `context` binds a ciphertext to its use. */
export type SecretBox = {
  seal(context: string, text: string): Promise<LedgerResult<SealedSecret>>;
  open(context: string, sealed: SealedSecret): Promise<LedgerResult<string>>;
};
export const sealedSecretSchema = z.object({
  nonce: z.string().regex(/^[a-f0-9]{24}$/),
  ciphertext: z
    .string()
    .regex(/^[a-f0-9]+$/)
    .max(4096),
});
export type SealedSecret = z.infer<typeof sealedSecretSchema>;

/**
 * An invite link: `https://<route>.<tunnel>/invite/<code>`. Plain HTTP is accepted only for loopback hosts, so a
 * session is never sent over the internet unencrypted.
 */
export function parseInviteUrl(text: string): LedgerResult<{ origin: string; code: string }> {
  const invalid = LedgerResult.error<never>(
    "invalid_input",
    "That is not a ghost-stream invite link. Paste the whole link the host shared (…/invite/…); nothing was joined.",
  );
  if (!URL.canParse(text.trim())) return invalid;
  const url = new URL(text.trim());
  const code = /^\/invite\/([a-f0-9]{32})$/.exec(url.pathname)?.[1];
  const loopback = ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname);
  if (
    !code ||
    url.username ||
    url.password ||
    !(url.protocol === "https:" || (url.protocol === "http:" && loopback))
  )
    return invalid;
  return LedgerResult.ok({ origin: url.origin, code });
}

/** What a paired host answers when an invite is redeemed (`POST /api/pairing`). */
export const hostPairingResultSchema = z.object({
  session: z.string().regex(/^[a-f0-9]{64}$/),
  member: z.object({ userId: twitchUserIdSchema, login: z.string(), grants: toolGrantsSchema }),
  host: z.object({ userId: twitchUserIdSchema, login: z.string() }),
});
export type HostPairingAnswer = z.infer<typeof hostPairingResultSchema>;

/** Another install this device is paired with, as a member. The session secret is stored sealed, never listed. */
export const hostWorkspaceSchema = z.object({
  id: z.uuid(),
  origin: z.url(),
  host: z.object({ userId: twitchUserIdSchema, login: z.string() }),
  member: z.object({ userId: twitchUserIdSchema, login: z.string(), grants: toolGrantsSchema }),
  pairedAt: z.iso.datetime(),
});
export type HostWorkspace = z.infer<typeof hostWorkspaceSchema>;
export type HostWorkspaceRecord = HostWorkspace & { readonly sealed: SealedSecret };

export type HostWorkspaceStore = {
  list(): LedgerResult<readonly HostWorkspace[]>;
  read(id: string): LedgerResult<HostWorkspaceRecord | null>;
  /** Adds or, for the same host and member, replaces (a re-pairing). */
  save(record: HostWorkspaceRecord): LedgerResult<void>;
  remove(id: string): LedgerResult<void>;
};

/** The calls a joining device makes to the host it pairs with. */
export type RemoteHost = {
  pair(origin: string, code: string, accessToken: string): Promise<LedgerResult<HostPairingAnswer>>;
  signOut(origin: string, session: string): Promise<LedgerResult<void>>;
};

export const hostJoinStatusSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("idle") }),
  z.object({
    kind: z.literal("waiting"),
    origin: z.string(),
    userCode: z.string(),
    verificationUri: z.url(),
    expiresAt: z.iso.datetime(),
  }),
  z.object({ kind: z.literal("joined"), workspace: hostWorkspaceSchema }),
  z.object({ kind: z.literal("failed"), message: z.string() }),
]);
export type HostJoinStatus = z.infer<typeof hostJoinStatusSchema>;

const sessionContext = (id: string) => `workspace-session:${id}`;

/**
 * Joining another install from an invite: a Device Code sign-in with no scopes proves who this person is, the host
 * redeems the invite with that token, and the token is revoked whatever happens. Twitch is polled only when the client
 * asks for status and the interval has passed.
 */
export function createWorkspaceJoin(dependencies: {
  readonly source: Pick<TwitchDeviceAuthSource, "start" | "poll">;
  readonly revoke: (accessToken: string) => Promise<LedgerResult<void>>;
  readonly remote: RemoteHost;
  readonly store: HostWorkspaceStore;
  readonly box: SecretBox;
  readonly now: () => Date;
  readonly id: () => string;
}) {
  const { source, remote, store, box, now } = dependencies;
  type Pending = {
    readonly origin: string;
    readonly code: string;
    readonly deviceCode: string;
    readonly userCode: string;
    readonly verificationUri: string;
    readonly expiresAt: number;
    intervalSeconds: number;
    nextPollAt: number;
  };
  let pending: Pending | null = null;
  let outcome: HostJoinStatus = { kind: "idle" };
  let polling: Promise<void> | null = null;

  async function finish(invite: Pending, accessToken: string): Promise<HostJoinStatus> {
    try {
      const answer = await remote.pair(invite.origin, invite.code, accessToken);
      if (!answer.ok) return { kind: "failed", message: answer.error.message };
      const workspace: HostWorkspace = {
        id: dependencies.id(),
        origin: invite.origin,
        host: answer.value.host,
        member: answer.value.member,
        pairedAt: now().toISOString(),
      };
      const sealed = await box.seal(sessionContext(workspace.id), answer.value.session);
      if (!sealed.ok) return { kind: "failed", message: sealed.error.message };
      const saved = store.save({ ...workspace, sealed: sealed.value });
      return saved.ok
        ? { kind: "joined", workspace }
        : { kind: "failed", message: saved.error.message };
    } finally {
      const revoked = await dependencies.revoke(accessToken);
      if (!revoked.ok) console.warn("workspace_join_proof_revoke_failed");
    }
  }

  async function poll(invite: Pending): Promise<void> {
    const result = await source.poll(invite, []);
    const at = now().getTime();
    if (!result.ok) {
      invite.nextPollAt = at + invite.intervalSeconds * 1000;
      return;
    }
    switch (result.value.kind) {
      case "pending":
        invite.nextPollAt = at + invite.intervalSeconds * 1000;
        return;
      case "slow_down":
        invite.intervalSeconds = result.value.intervalSeconds;
        invite.nextPollAt = at + invite.intervalSeconds * 1000;
        return;
      case "denied":
        pending = null;
        outcome = {
          kind: "failed",
          message: "Sign-in was declined on Twitch. Paste the invite again to retry.",
        };
        return;
      case "expired":
        pending = null;
        outcome = {
          kind: "failed",
          message: "The Twitch code expired. Paste the invite again for a new code.",
        };
        return;
      case "authorized":
        pending = null;
        outcome = await finish(invite, result.value.tokens.accessToken);
    }
  }

  async function status(): Promise<LedgerResult<HostJoinStatus>> {
    const invite = pending;
    if (invite) {
      const at = now().getTime();
      if (at >= invite.expiresAt) {
        pending = null;
        outcome = {
          kind: "failed",
          message: "The Twitch code expired. Paste the invite again for a new code.",
        };
      } else if (at >= invite.nextPollAt) {
        polling ??= poll(invite).finally(() => {
          polling = null;
        });
        await polling;
      }
    }
    if (pending)
      return LedgerResult.ok({
        kind: "waiting",
        origin: pending.origin,
        userCode: pending.userCode,
        verificationUri: pending.verificationUri,
        expiresAt: new Date(pending.expiresAt).toISOString(),
      });
    return LedgerResult.ok(outcome);
  }

  async function session(
    id: string,
  ): Promise<LedgerResult<{ origin: string; session: string; workspace: HostWorkspace }>> {
    const record = store.read(id);
    if (!record.ok) return record;
    if (!record.value)
      return LedgerResult.error(
        "not_found",
        "This workspace is no longer saved on this device. Join it again from an invite.",
      );
    const { sealed, ...workspace } = record.value;
    const opened = await box.open(sessionContext(id), sealed);
    return opened.ok
      ? LedgerResult.ok({ origin: workspace.origin, session: opened.value, workspace })
      : opened;
  }

  return {
    /** Starts joining from an invite link; replaces a join still waiting for Twitch. */
    async start(inviteUrl: string): Promise<LedgerResult<HostJoinStatus>> {
      const invite = parseInviteUrl(inviteUrl);
      if (!invite.ok) return invite;
      if (polling) await polling;
      // No scopes: the token only proves who signs in, and the host revokes it.
      const started = await source.start([]);
      if (!started.ok) return started;
      const at = now().getTime();
      pending = {
        ...invite.value,
        deviceCode: started.value.deviceCode,
        userCode: started.value.userCode,
        verificationUri: started.value.verificationUri,
        expiresAt: at + started.value.expiresInSeconds * 1000,
        intervalSeconds: started.value.intervalSeconds,
        nextPollAt: at + started.value.intervalSeconds * 1000,
      };
      outcome = { kind: "idle" };
      return status();
    },
    status,
    list: () => store.list(),
    /** The workspace's address and session, for this device's client to connect with. */
    session,
    /** Signs this device out at the host when it is reachable, then forgets the workspace either way. */
    async leave(id: string): Promise<LedgerResult<void>> {
      const opened = await session(id);
      if (opened.ok) {
        const signedOut = await remote.signOut(opened.value.origin, opened.value.session);
        if (!signedOut.ok) console.warn("workspace_leave_sign_out_failed");
      }
      return store.remove(id);
    },
  };
}

export type WorkspaceJoin = ReturnType<typeof createWorkspaceJoin>;

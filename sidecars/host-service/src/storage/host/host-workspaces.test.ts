import { expect, it } from "bun:test";
import { createWorkspaceJoin, parseInviteUrl } from "@ghost-stream/domain/host/host-workspaces.ts";
import type { HostPairingAnswer, RemoteHost } from "@ghost-stream/domain/host/host-workspaces.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchDevicePoll } from "@ghost-stream/domain/twitch/auth/twitch-device-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createSecretBox } from "../../adapters/host/secret-box";
import { createLocalLedger } from "../local-ledger";

const code = "0123456789abcdef0123456789abcdef";
const invite = `https://f00dfeed12345678.abc.opentunnel.xyz/invite/${code}`;
const answer: HostPairingAnswer = {
  session: "ab".repeat(32),
  member: { userId: twitchUserIdSchema.parse("2002"), login: "crew", grants: ["calls"] },
  host: { userId: twitchUserIdSchema.parse("1001"), login: "sampleviewer" },
};

async function fixture(pairResult: LedgerResult<HostPairingAnswer> = LedgerResult.ok(answer)) {
  const database = createLocalLedger(":memory:");
  const box = await createSecretBox("cd".repeat(32));
  if (!box.ok) throw new Error(box.error.message);
  let clock = Date.parse("2026-11-10T12:00:00Z");
  let next: TwitchDevicePoll = { kind: "pending" };
  const scopes: (readonly string[])[] = [];
  const revoked: string[] = [];
  const paired: { origin: string; code: string; token: string }[] = [];
  const signedOut: string[] = [];
  const remote: RemoteHost = {
    pair: async (origin, inviteCode, token) => {
      paired.push({ origin, code: inviteCode, token });
      return pairResult;
    },
    signOut: async (_origin, session) => {
      signedOut.push(session);
      return LedgerResult.ok(undefined);
    },
  };
  const join = createWorkspaceJoin({
    source: {
      start: async (requested) => {
        scopes.push(requested);
        return LedgerResult.ok({
          deviceCode: "device",
          userCode: "WXYZ1234",
          verificationUri: "https://www.twitch.tv/activate?device-code=WXYZ1234",
          expiresInSeconds: 1800,
          intervalSeconds: 5,
        });
      },
      poll: async () => LedgerResult.ok(next),
    },
    revoke: async (token) => {
      revoked.push(token);
      return LedgerResult.ok(undefined);
    },
    remote,
    store: database.hostWorkspaces,
    box: box.value,
    now: () => new Date(clock),
    id: () => crypto.randomUUID(),
  });
  return {
    database,
    join,
    scopes,
    revoked,
    paired,
    signedOut,
    authorize: () => {
      next = { kind: "authorized", tokens: { accessToken: "proof-token", refreshToken: "unused" } };
    },
    advance: (ms: number) => {
      clock += ms;
    },
  };
}

it("accepts only invite links, and plain HTTP only on loopback", () => {
  expect(parseInviteUrl(invite)).toEqual({
    ok: true,
    value: { origin: "https://f00dfeed12345678.abc.opentunnel.xyz", code },
  });
  expect(parseInviteUrl(`http://127.0.0.1:3091/invite/${code}`).ok).toBe(true);
  for (const bad of [
    `http://example.com/invite/${code}`,
    `https://example.com/invites/${code}`,
    `https://example.com/invite/${code.slice(1)}`,
    `https://user:pass@example.com/invite/${code}`,
    "not a link",
  ])
    expect(parseInviteUrl(bad).ok).toBe(false);
});

it("proves identity with no scopes, pairs, seals the session and always revokes the proof", async () => {
  const f = await fixture();
  try {
    const waiting = await f.join.start(invite);
    expect(waiting).toMatchObject({ ok: true, value: { kind: "waiting", userCode: "WXYZ1234" } });
    expect(f.scopes).toEqual([[]]);
    f.advance(5000);
    expect(await f.join.status()).toMatchObject({ ok: true, value: { kind: "waiting" } });
    f.authorize();
    f.advance(5000);
    const joined = await f.join.status();
    if (!joined.ok || joined.value.kind !== "joined") throw new Error("not joined");
    expect(f.paired).toEqual([
      { origin: "https://f00dfeed12345678.abc.opentunnel.xyz", code, token: "proof-token" },
    ]);
    expect(f.revoked).toEqual(["proof-token"]);
    // The listed workspace carries no secret; the stored one only opens through the keyring key.
    const listed = f.join.list();
    expect(JSON.stringify(listed)).not.toContain(answer.session);
    const stored = JSON.stringify(f.database.hostWorkspaces.read(joined.value.workspace.id));
    expect(stored).not.toContain(answer.session);
    const opened = await f.join.session(joined.value.workspace.id);
    expect(opened).toMatchObject({ ok: true, value: { session: answer.session } });

    expect((await f.join.leave(joined.value.workspace.id)).ok).toBe(true);
    expect(f.signedOut).toEqual([answer.session]);
    expect(f.join.list()).toEqual({ ok: true, value: [] });
  } finally {
    f.database.close();
  }
});

it("reports the host's refusal and still revokes the proof token", async () => {
  const f = await fixture(
    LedgerResult.error("access_denied", "This invite was already used, cancelled or has expired."),
  );
  try {
    await f.join.start(invite);
    f.authorize();
    f.advance(5000);
    expect(await f.join.status()).toMatchObject({
      ok: true,
      value: { kind: "failed", message: "This invite was already used, cancelled or has expired." },
    });
    expect(f.revoked).toEqual(["proof-token"]);
    expect(f.join.list()).toEqual({ ok: true, value: [] });
  } finally {
    f.database.close();
  }
});

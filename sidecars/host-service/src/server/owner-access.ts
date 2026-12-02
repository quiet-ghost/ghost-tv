import { timingSafeEqual } from "node:crypto";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LocalAccess } from "./local-access";

const cookieName = "ghost_stream_owner";
const connectLifetimeMs = 5 * 60_000;
const sessionLifetimeMs = 30 * 24 * 60 * 60_000;
/** Bounds keep a misbehaving local client from growing memory; the oldest entries are dropped first. */
const maxConnectCodes = 32;
const maxSessions = 64;

const randomHex = () => Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("hex");
const digest = async (value: string) =>
  Buffer.from(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value)));

const denied = () =>
  LedgerResult.error<LedgerActor>(
    "access_denied",
    "This request has no owner credential. Open the dashboard from the ghost-stream app (or a fresh connect link); nothing was changed.",
  );

function remember(entries: Map<string, number>, key: string, expiresAt: number, limit: number) {
  entries.set(key, expiresAt);
  for (const oldest of entries.keys()) {
    if (entries.size <= limit) break;
    entries.delete(oldest);
  }
}

/** Accepts a live, unexpired entry; expired entries are removed when seen. */
function live(entries: Map<string, number>, key: string, at: number): boolean {
  const expiresAt = entries.get(key);
  if (expiresAt === undefined) return false;
  if (expiresAt >= at) return true;
  entries.delete(key);
  return false;
}

/**
 * Owner access for the standalone service: the loopback Host/Origin checks of `LocalAccess`, plus either the
 * per-start secret from `service.json` (the desktop client) or a dashboard session cookie issued from a single-use
 * connect link. Only digests are kept, in memory, so a restart signs browser dashboards out.
 */
export function createOwnerAccess(options: { readonly port: number; readonly now: () => Date }) {
  const policy = LocalAccess.policy([options.port], { kind: "disabled" });
  const origin = `http://127.0.0.1:${options.port}`;
  const secret = randomHex();
  const secretDigest = digest(secret);
  const connectCodes = new Map<string, number>();
  const sessions = new Map<string, number>();

  async function hasCredential(request: Request): Promise<boolean> {
    const bearer = /^Bearer ([a-f0-9]{64})$/.exec(request.headers.get("Authorization") ?? "")?.[1];
    if (bearer) return timingSafeEqual(await digest(bearer), await secretDigest);
    const cookie = new RegExp(`(?:^|;\\s*)${cookieName}=([a-f0-9]{64})(?:;|$)`).exec(
      request.headers.get("Cookie") ?? "",
    )?.[1];
    if (!cookie) return false;
    return live(sessions, (await digest(cookie)).toString("hex"), options.now().getTime());
  }

  return {
    /** Written to `service.json` for the desktop client; never logged. */
    secret,
    async resolve(request: Request): Promise<LedgerResult<LedgerActor>> {
      const network = LocalAccess.resolve(request, policy);
      if (!network.ok) return network;
      // Owner-only until member grants replace the fixed profiles (slice 3 of specs/standalone-host.md).
      return (await hasCredential(request)) ? LedgerResult.ok(LedgerActor.owner) : denied();
    },
    /** A single-use loopback link that signs a browser in to the legacy dashboard. */
    async connectLink(): Promise<string> {
      const code = randomHex();
      remember(
        connectCodes,
        (await digest(code)).toString("hex"),
        options.now().getTime() + connectLifetimeMs,
        maxConnectCodes,
      );
      return `${origin}/auth/connect/${code}`;
    },
    /** Consumes a connect code; returns the `Set-Cookie` value, or null for an unknown, used or expired code. */
    async connect(code: string): Promise<{ readonly cookie: string } | null> {
      if (!/^[a-f0-9]{64}$/.test(code)) return null;
      const key = (await digest(code)).toString("hex");
      const at = options.now().getTime();
      const valid = live(connectCodes, key, at);
      connectCodes.delete(key);
      if (!valid) return null;
      const session = randomHex();
      remember(
        sessions,
        (await digest(session)).toString("hex"),
        at + sessionLifetimeMs,
        maxSessions,
      );
      return {
        cookie: `${cookieName}=${session}; Path=/; HttpOnly; SameSite=Strict; Max-Age=${sessionLifetimeMs / 1000}`,
      };
    },
  };
}

export type OwnerAccess = ReturnType<typeof createOwnerAccess>;

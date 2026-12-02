import { z } from "zod";
import { twitchUserIdSchema } from "./twitch-identity";
import type { TwitchIdentity, TwitchTokenIdentity, TwitchUserId } from "./twitch-identity";
import type { LedgerResult } from "../../ledger-result";

/** Only encrypted token pairs cross the persistence boundary. */
export const twitchTokensSchema = z.object({
  accessToken: z
    .string()
    .regex(/^[a-zA-Z0-9_-]+$/)
    .max(2048),
  refreshToken: z.string().min(1).max(4096),
});
export type TwitchTokens = z.infer<typeof twitchTokensSchema>;
export const twitchSealedTokensSchema = z.object({
  nonce: z.string().regex(/^[a-f0-9]{24}$/),
  ciphertext: z
    .string()
    .regex(/^[a-f0-9]+$/)
    .min(32)
    .max(32768),
});
export type TwitchSealedTokens = z.infer<typeof twitchSealedTokensSchema>;

/** Validated account snapshots use revisions to prevent stale refreshes from restoring revoked grants. */
export const twitchAccountSchema = z.object({
  userId: twitchUserIdSchema,
  login: z.string().min(1).max(25),
  scopes: z.array(z.string()).max(200),
  expiresAt: z.number().int().nonnegative(),
  validatedAt: z.number().int().nonnegative(),
  revision: z.uuid(),
  tokens: twitchSealedTokensSchema,
});
export type TwitchAccount = z.infer<typeof twitchAccountSchema>;
export const twitchSessionSchema = z.object({
  digest: z.string().regex(/^[a-f0-9]{64}$/),
  userId: twitchUserIdSchema,
  expiresAt: z.number().int().nonnegative(),
});
export type TwitchSession = z.infer<typeof twitchSessionSchema>;

/** SQLite owns atomic account/session changes; bearer session secrets are never stored. */
export type TwitchAuthStore = {
  accounts(): LedgerResult<readonly TwitchAccount[]>;
  account(userId: TwitchUserId): LedgerResult<TwitchAccount | null>;
  session(digest: string, now: number): LedgerResult<TwitchSession | null>;
  renewSession(session: TwitchSession, now: number): LedgerResult<TwitchSession>;
  connect(account: TwitchAccount, session: TwitchSession): LedgerResult<void>;
  update(account: TwitchAccount, expectedRevision: string): LedgerResult<void>;
  remove(userId: TwitchUserId, expectedRevision: string): LedgerResult<void>;
  logout(digest: string): LedgerResult<void>;
};

/** App/user-bound encryption and cryptographic browser secrets stay behind the adapter. */
export type TwitchTokenVault = {
  secret(): string;
  revision(): string;
  digest(secret: string): Promise<string>;
  seal(userId: TwitchUserId, tokens: TwitchTokens): Promise<LedgerResult<TwitchSealedTokens>>;
  open(userId: TwitchUserId, sealed: TwitchSealedTokens): Promise<LedgerResult<TwitchTokens>>;
};

/** A dropped message is not a successful send, even when Helix returns HTTP 200. */
export const twitchSendResultSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("sent"), messageId: z.string().min(1) }),
  z.object({ kind: z.literal("dropped"), code: z.string(), message: z.string() }),
]);
export type TwitchSendResult = z.infer<typeof twitchSendResultSchema>;
export const twitchSendInputSchema = z.strictObject({
  channelId: twitchUserIdSchema,
  message: z.string().trim().min(1).max(500),
  replyTo: z.string().min(1).max(128).optional(),
});
export type TwitchSendInput = z.infer<typeof twitchSendInputSchema>;

/** Outbound OAuth/Helix operations never select an account implicitly or retry message mutations. */
export type TwitchOAuthSource = {
  authorizeUrl(state: string): string;
  exchange(code: string): Promise<LedgerResult<TwitchTokens>>;
  refresh(refreshToken: string): Promise<LedgerResult<TwitchTokens>>;
  validate(accessToken: string): Promise<LedgerResult<TwitchTokenIdentity>>;
  revoke(accessToken: string): Promise<LedgerResult<void>>;
  send(
    accessToken: string,
    actor: TwitchUserId,
    input: TwitchSendInput,
  ): Promise<LedgerResult<TwitchSendResult>>;
};

/** Browser projections deliberately exclude OAuth tokens, session secrets, and encrypted payloads. */
export const twitchAuthStatusSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("setup_required") }),
  z.object({ kind: z.literal("signed_out"), connectionOrigin: z.string().url() }),
  z.object({
    kind: z.literal("connected"),
    connectionOrigin: z.string().url(),
    account: z.object({
      userId: twitchUserIdSchema,
      role: z.enum(["owner", "member"]),
      login: z.string(),
      scopes: z.array(z.string()),
    }),
    channels: z.array(z.object({ userId: twitchUserIdSchema, login: z.string() })).max(1),
  }),
]);
export type TwitchAuthStatus = z.infer<typeof twitchAuthStatusSchema>;
/** Resolved credentials stay server-side for EventSub and explicit-actor Helix calls. */
export type TwitchAuthorizedAccount = {
  readonly account: TwitchAccount;
  readonly identity: TwitchIdentity;
  readonly tokens: TwitchTokens;
};

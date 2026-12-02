import { z } from "zod";
import type { LedgerResult } from "../ledger-result.ts";

/** Opaque browser-source capability; never place this value in logs or persistent browser storage. */
export const huntOverlaySecretSchema = z.string().regex(/^[A-Za-z0-9_-]{43}$/);
/** A separate 256-bit encryption key makes existing source links recoverable by their owner. */
export const huntOverlayKeySchema = z
  .string()
  .regex(/^[\da-f]{64}$/i, "Use a 32-byte overlay key encoded as 64 hexadecimal characters.");
/** Stored credentials contain a lookup digest and an authenticated encrypted copy, never plaintext. */
export const huntOverlayCredentialSchema = z.object({
  digest: z.string().regex(/^[\da-f]{64}$/),
  sealed: z.object({
    version: z.literal(1),
    nonce: z.string().regex(/^[A-Za-z0-9_-]{16}$/),
    ciphertext: z
      .string()
      .min(60)
      .max(128)
      .regex(/^[A-Za-z0-9_-]+$/),
  }),
});
/** Only the credentials adapter may recover the secret from its stored envelope. */
export type HuntOverlayCredential = z.infer<typeof huntOverlayCredentialSchema>;
/** Cryptography stays behind this injected capability; owner binding is authenticated on recovery. */
export interface HuntOverlayCredentials {
  issue(
    ownerId: string,
  ): Promise<LedgerResult<{ readonly secret: string; readonly credential: HuntOverlayCredential }>>;
  recover(ownerId: string, credential: HuntOverlayCredential): Promise<LedgerResult<string>>;
  digest(secret: string): Promise<LedgerResult<string>>;
}

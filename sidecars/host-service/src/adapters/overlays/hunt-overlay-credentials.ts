import {
  huntOverlayKeySchema,
  huntOverlaySecretSchema,
} from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";
import type { HuntOverlayCredentials } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const keyFailure = () =>
  LedgerResult.error<never>(
    "overlay_key_unavailable",
    "The saved overlay link could not be recovered. The existing link and hunt data are preserved. Restore the configured overlay encryption key or generate a replacement link.",
  );
const invalidLink = () =>
  LedgerResult.error<never>(
    "overlay_link_invalid",
    "This overlay link is unavailable. Copy the current link from Widgets.",
  );
const bytes = (value: string) => Uint8Array.from(Buffer.from(value, "base64url"));

/** AES-GCM binds recoverable source secrets to their owner; public reads need only the SHA-256 digest. */
export async function createHuntOverlayCredentials(
  rawKey: string,
  cryptography: Crypto = crypto,
): Promise<LedgerResult<HuntOverlayCredentials>> {
  const parsed = huntOverlayKeySchema.safeParse(rawKey);
  if (!parsed.success) return keyFailure();
  try {
    const key = await cryptography.subtle.importKey(
      "raw",
      Uint8Array.from(Buffer.from(parsed.data, "hex")),
      "AES-GCM",
      false,
      ["encrypt", "decrypt"],
    );
    const encoder = new TextEncoder();
    const context = (ownerId: string) =>
      encoder.encode(JSON.stringify(["rainbet-hunt-overlay", 1, ownerId]));
    const digest = async (secret: string): Promise<LedgerResult<string>> => {
      if (!huntOverlaySecretSchema.safeParse(secret).success) return invalidLink();
      try {
        return LedgerResult.ok(
          Buffer.from(await cryptography.subtle.digest("SHA-256", encoder.encode(secret))).toString(
            "hex",
          ),
        );
      } catch {
        return LedgerResult.error(
          "overlay_key_unavailable",
          "Overlay credential verification is unavailable. Retry after the server restarts.",
        );
      }
    };
    return LedgerResult.ok({
      digest,
      async issue(ownerId) {
        try {
          const secret = Buffer.from(cryptography.getRandomValues(new Uint8Array(32))).toString(
            "base64url",
          );
          const hashed = await digest(secret);
          if (!hashed.ok) return hashed;
          const nonce = cryptography.getRandomValues(new Uint8Array(12));
          const encrypted = await cryptography.subtle.encrypt(
            { name: "AES-GCM", iv: nonce, additionalData: context(ownerId) },
            key,
            encoder.encode(secret),
          );
          return LedgerResult.ok({
            secret,
            credential: {
              digest: hashed.value,
              sealed: {
                version: 1,
                nonce: Buffer.from(nonce).toString("base64url"),
                ciphertext: Buffer.from(encrypted).toString("base64url"),
              },
            },
          });
        } catch {
          return LedgerResult.error(
            "overlay_key_unavailable",
            "Could not generate an overlay link. The existing link is preserved; check the overlay key configuration and retry.",
          );
        }
      },
      async recover(ownerId, credential) {
        try {
          const plaintext = await cryptography.subtle.decrypt(
            {
              name: "AES-GCM",
              iv: bytes(credential.sealed.nonce),
              additionalData: context(ownerId),
            },
            key,
            bytes(credential.sealed.ciphertext),
          );
          const secret = huntOverlaySecretSchema.safeParse(
            new TextDecoder("utf-8", { fatal: true }).decode(plaintext),
          );
          if (!secret.success) return keyFailure();
          const hashed = await digest(secret.data);
          return hashed.ok && hashed.value === credential.digest
            ? LedgerResult.ok(secret.data)
            : keyFailure();
        } catch {
          return keyFailure();
        }
      },
    });
  } catch {
    return keyFailure();
  }
}

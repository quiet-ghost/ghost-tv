import {
  twitchSealedTokensSchema,
  twitchTokensSchema,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchTokenVault } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const unavailable = () =>
  LedgerResult.error<never>(
    "storage_unavailable",
    "Twitch credentials could not be encrypted or recovered. Restore TWITCH_TOKEN_KEY or reconnect the account; no credentials were exposed.",
  );
const bytes = (value: string) => Uint8Array.from(Buffer.from(value, "hex"));

/** AES-GCM authenticates the app and Twitch user as well as each token pair; the key never enters SQLite. */
export async function createTwitchTokenVault(
  rawKey: string,
  clientId: string,
  cryptography: Crypto = crypto,
): Promise<LedgerResult<TwitchTokenVault>> {
  if (!/^[a-fA-F0-9]{64}$/.test(rawKey)) return unavailable();
  try {
    const key = await cryptography.subtle.importKey("raw", bytes(rawKey), "AES-GCM", false, [
      "encrypt",
      "decrypt",
    ]);
    const encoder = new TextEncoder();
    const context = (userId: string) =>
      encoder.encode(JSON.stringify(["rainbet-twitch", 1, clientId, userId]));
    return LedgerResult.ok({
      secret: () => Buffer.from(cryptography.getRandomValues(new Uint8Array(32))).toString("hex"),
      revision: () => cryptography.randomUUID(),
      digest: async (secret) =>
        Buffer.from(await cryptography.subtle.digest("SHA-256", encoder.encode(secret))).toString(
          "hex",
        ),
      async seal(userId, tokens) {
        try {
          const parsed = twitchTokensSchema.safeParse(tokens);
          if (!parsed.success) return unavailable();
          const nonce = cryptography.getRandomValues(new Uint8Array(12));
          const ciphertext = await cryptography.subtle.encrypt(
            { name: "AES-GCM", iv: nonce, additionalData: context(userId) },
            key,
            encoder.encode(JSON.stringify(parsed.data)),
          );
          return LedgerResult.ok({
            nonce: Buffer.from(nonce).toString("hex"),
            ciphertext: Buffer.from(ciphertext).toString("hex"),
          });
        } catch {
          return unavailable();
        }
      },
      async open(userId, sealed) {
        try {
          const parsed = twitchSealedTokensSchema.safeParse(sealed);
          if (!parsed.success) return unavailable();
          const plaintext = await cryptography.subtle.decrypt(
            { name: "AES-GCM", iv: bytes(parsed.data.nonce), additionalData: context(userId) },
            key,
            bytes(parsed.data.ciphertext),
          );
          const tokens = twitchTokensSchema.safeParse(
            JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(plaintext)),
          );
          return tokens.success ? LedgerResult.ok(tokens.data) : unavailable();
        } catch {
          return unavailable();
        }
      },
    });
  } catch {
    return unavailable();
  }
}

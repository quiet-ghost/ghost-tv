import type { SecretBox } from "@ghost-stream/domain/host/host-workspaces.ts";
import { sealedSecretSchema } from "@ghost-stream/domain/host/host-workspaces.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const unavailable = () =>
  LedgerResult.error<never>(
    "storage_unavailable",
    "A saved secret could not be encrypted or recovered with this device's keyring key. Join the workspace again; nothing was exposed.",
  );
const hex = (bytes: ArrayBuffer | Uint8Array) => Buffer.from(new Uint8Array(bytes)).toString("hex");

/** AES-GCM under the OS-keyring key; `context` is authenticated, so a ciphertext only opens for its own use. */
export async function createSecretBox(rawKey: string): Promise<LedgerResult<SecretBox>> {
  if (!/^[a-fA-F0-9]{64}$/.test(rawKey)) return unavailable();
  const key = await crypto.subtle.importKey("raw", Buffer.from(rawKey, "hex"), "AES-GCM", false, [
    "encrypt",
    "decrypt",
  ]);
  const encoder = new TextEncoder();
  const additional = (context: string) =>
    encoder.encode(JSON.stringify(["ghost-stream-secret", 1, context]));
  return LedgerResult.ok({
    async seal(context, text) {
      try {
        const nonce = crypto.getRandomValues(new Uint8Array(12));
        const ciphertext = await crypto.subtle.encrypt(
          { name: "AES-GCM", iv: nonce, additionalData: additional(context) },
          key,
          encoder.encode(text),
        );
        return LedgerResult.ok({ nonce: hex(nonce), ciphertext: hex(ciphertext) });
      } catch {
        return unavailable();
      }
    },
    async open(context, sealed) {
      try {
        const parsed = sealedSecretSchema.parse(sealed);
        const plaintext = await crypto.subtle.decrypt(
          {
            name: "AES-GCM",
            iv: Buffer.from(parsed.nonce, "hex"),
            additionalData: additional(context),
          },
          key,
          Buffer.from(parsed.ciphertext, "hex"),
        );
        return LedgerResult.ok(new TextDecoder("utf-8", { fatal: true }).decode(plaintext));
      } catch {
        return unavailable();
      }
    },
  });
}

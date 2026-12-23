/**
 * Minisign keys and signatures as ghost-tv reads them (Ed25519 over the file's BLAKE2b-512 hash),
 * for the throwaway key the Windows update check signs its loopback feed with. Never a release
 * key: one is made per build, and only test builds carry it.
 */
import { createHash, createPrivateKey, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { Schema } from "effect";

export const TestKey = Schema.Struct({ publicKey: Schema.String, keyId: Schema.String, secretPem: Schema.String });
export type TestKey = typeof TestKey.Type;

/** A new key pair; `publicKey` is the `RW…` line ghost-tv is built with. */
export function newKey(): TestKey {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const raw = Buffer.from(publicKey.export({ format: "jwk" }).x ?? "", "base64url");
  if (raw.length !== 32) throw new Error(`an Ed25519 public key is 32 bytes, not ${raw.length}`);
  const id = randomBytes(8);
  return {
    publicKey: Buffer.concat([Buffer.from("Ed"), id, raw]).toString("base64"),
    keyId: id.toString("hex"),
    secretPem: privateKey.export({ format: "pem", type: "pkcs8" }).toString(),
  };
}

/** The `.minisig` file for `data`. */
export function signFile(key: TestKey, data: Buffer, trusted = "ghost-tv update check, throwaway key"): string {
  const secret = createPrivateKey(key.secretPem);
  const signature = sign(null, createHash("blake2b512").update(data).digest(), secret);
  const global = sign(null, Buffer.concat([signature, Buffer.from(trusted)]), secret);
  const line = Buffer.concat([Buffer.from("ED"), Buffer.from(key.keyId, "hex"), signature]).toString("base64");
  return `untrusted comment: signature from a throwaway test key\n${line}\ntrusted comment: ${trusted}\n${global.toString("base64")}\n`;
}

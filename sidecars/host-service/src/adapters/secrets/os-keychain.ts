import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

/** The subset of `Bun.secrets` used here; tests pass an in-memory backend. */
export type KeychainBackend = {
  get(options: { service: string; name: string }): Promise<string | null>;
  set(options: { service: string; name: string; value: string }): Promise<void>;
};

/** One application's entries in the OS credential store (libsecret, Windows Credential Manager, macOS Keychain). */
export type OsKeychain = {
  get(name: string): Promise<LedgerResult<string | null>>;
  set(name: string, value: string): Promise<LedgerResult<void>>;
};

const unavailable = <T>(): LedgerResult<T> =>
  LedgerResult.error(
    "storage_unavailable",
    "The OS keyring is unavailable, so Twitch credentials cannot be unlocked. On Linux, start a Secret Service keyring (for example gnome-keyring) and unlock it; on Windows, sign in to a normal user session. No credentials were changed.",
  );

/** This process's in-memory entries, shared by every keychain it creates. */
const memoryEntries = new Map<string, string>();

const memoryBackend: KeychainBackend = {
  async get({ service, name }) {
    return memoryEntries.get(`${service}\u0000${name}`) ?? null;
  },
  async set({ service, name, value }) {
    memoryEntries.set(`${service}\u0000${name}`, value);
  },
};

/**
 * The OS keyring, or with `GHOST_STREAM_KEYRING=memory` this process's memory: isolated test runs that must not
 * touch or prompt for the person's keyring. ghost-tv's debug builds pass it on with `GHOST_TV_KEYRING=memory`; its
 * release builds strip it (`supervisor.rs`). Saved Twitch grants then last only until the service stops.
 */
export function keychainBackend(mode: string | undefined): KeychainBackend {
  return mode === "memory" ? memoryBackend : Bun.secrets;
}

export function createOsKeychain(
  service: string,
  backend: KeychainBackend = keychainBackend(process.env["GHOST_STREAM_KEYRING"]),
): OsKeychain {
  return {
    async get(name) {
      try {
        return LedgerResult.ok(await backend.get({ service, name }));
      } catch {
        return unavailable();
      }
    },
    async set(name, value) {
      try {
        await backend.set({ service, name, value });
        return LedgerResult.ok(undefined);
      } catch {
        return unavailable();
      }
    },
  };
}

const tokenKeyName = "twitch-token-key";

/**
 * Returns the AES-256 key for the Twitch token vault, creating it on first use. A malformed stored key is reported,
 * never overwritten: replacing it would make every saved token unrecoverable.
 */
export async function loadOrCreateTokenKey(keychain: OsKeychain): Promise<LedgerResult<string>> {
  const stored = await keychain.get(tokenKeyName);
  if (!stored.ok) return stored;
  if (stored.value !== null) {
    return /^[a-f0-9]{64}$/.test(stored.value)
      ? LedgerResult.ok(stored.value)
      : LedgerResult.error(
          "storage_unavailable",
          `The keyring entry "${tokenKeyName}" is not a valid token key. Restore it from a backup, or delete it and sign in with Twitch again; it was left unchanged.`,
        );
  }
  const created = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("hex");
  const saved = await keychain.set(tokenKeyName, created);
  return saved.ok ? LedgerResult.ok(created) : saved;
}

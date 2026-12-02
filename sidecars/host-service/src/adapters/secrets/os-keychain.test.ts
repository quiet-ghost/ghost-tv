import { expect, it } from "bun:test";
import { createOsKeychain, keychainBackend, loadOrCreateTokenKey } from "./os-keychain";
import type { KeychainBackend } from "./os-keychain";

const key = (options: { service: string; name: string }) => `${options.service}/${options.name}`;

function memoryBackend(): KeychainBackend & { readonly entries: Map<string, string> } {
  const entries = new Map<string, string>();
  return {
    entries,
    get: async (options) => entries.get(key(options)) ?? null,
    set: async (options) => {
      entries.set(key(options), options.value);
    },
  };
}

it("creates a 256-bit token key once and returns the same key afterwards", async () => {
  const backend = memoryBackend();
  const keychain = createOsKeychain("ghost-stream-test", backend);
  const first = await loadOrCreateTokenKey(keychain);
  if (!first.ok) throw new Error(first.error.message);
  expect(first.value).toMatch(/^[a-f0-9]{64}$/);
  expect(backend.entries.get("ghost-stream-test/twitch-token-key")).toBe(first.value);
  const second = await loadOrCreateTokenKey(keychain);
  expect(second).toEqual(first);
});

it("refuses a malformed stored key instead of replacing it, so existing tokens stay recoverable", async () => {
  const backend = memoryBackend();
  backend.entries.set("ghost-stream-test/twitch-token-key", "not-a-key");
  const result = await loadOrCreateTokenKey(createOsKeychain("ghost-stream-test", backend));
  expect(result.ok).toBe(false);
  expect(backend.entries.get("ghost-stream-test/twitch-token-key")).toBe("not-a-key");
});

it("explains an unavailable keyring without writing anything", async () => {
  const failing: KeychainBackend = {
    get: async () => {
      throw new Error("No such interface org.freedesktop.Secret.Service");
    },
    set: async () => {
      throw new Error("unreachable");
    },
  };
  const result = await loadOrCreateTokenKey(createOsKeychain("ghost-stream-test", failing));
  expect(result.ok).toBe(false);
  if (!result.ok) {
    expect(result.error.code).toBe("storage_unavailable");
    expect(result.error.message).toContain("keyring");
  }
});

it("keeps secrets in this process's memory only when asked, sharing them across keychains", async () => {
  expect(keychainBackend(undefined)).toBe(Bun.secrets);
  expect(keychainBackend("system")).toBe(Bun.secrets);
  const first = createOsKeychain("ghost-stream-memory-test", keychainBackend("memory"));
  const created = await loadOrCreateTokenKey(first);
  if (!created.ok) throw new Error(created.error.message);
  const second = createOsKeychain("ghost-stream-memory-test", keychainBackend("memory"));
  expect(await loadOrCreateTokenKey(second)).toEqual(created);
});

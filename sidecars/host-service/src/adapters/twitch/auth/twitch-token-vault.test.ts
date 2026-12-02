import { expect, it } from "bun:test";
import { createTwitchTokenVault } from "./twitch-token-vault";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

it("recovers token pairs across restarts but rejects a different user, app, key, or modified ciphertext", async () => {
  const user = twitchUserIdSchema.parse("123");
  const first = await createTwitchTokenVault("ab".repeat(32), "test-app");
  if (!first.ok) throw new Error(first.error.message);
  const tokens = { accessToken: "private-access", refreshToken: "private-refresh%/+=" };
  const sealed = await first.value.seal(user, tokens);
  if (!sealed.ok) throw new Error(sealed.error.message);
  const restored = await createTwitchTokenVault("ab".repeat(32), "test-app");
  if (!restored.ok) throw new Error(restored.error.message);
  expect(await restored.value.open(user, sealed.value)).toEqual({ ok: true, value: tokens });
  expect((await restored.value.open(twitchUserIdSchema.parse("456"), sealed.value)).ok).toBe(false);
  for (const [key, app] of [
    ["cd".repeat(32), "test-app"],
    ["ab".repeat(32), "other-app"],
  ]) {
    if (!key || !app) throw new Error("Invalid fixture");
    const changed = await createTwitchTokenVault(key, app);
    if (!changed.ok) throw new Error(changed.error.message);
    expect((await changed.value.open(user, sealed.value)).ok).toBe(false);
  }
  const modified = { ...sealed.value, ciphertext: "00".repeat(sealed.value.ciphertext.length / 2) };
  const result = await restored.value.open(user, modified);
  expect(result.ok).toBe(false);
  expect(JSON.stringify(result)).not.toContain("private");
});

import { expect, it } from "bun:test";
import { createHuntOverlayCredentials } from "./hunt-overlay-credentials";

it("recovers the same opaque link across adapters while binding encrypted credentials to their owner and key", async () => {
  const first = await createHuntOverlayCredentials("11".repeat(32));
  const restarted = await createHuntOverlayCredentials("11".repeat(32));
  const wrongKey = await createHuntOverlayCredentials("22".repeat(32));
  if (!first.ok || !restarted.ok || !wrongKey.ok)
    throw new Error("Crypto fixture could not initialize");
  const issued = await first.value.issue("owner");
  if (!issued.ok) throw new Error(issued.error.message);
  expect(JSON.stringify(issued.value.credential)).not.toContain(issued.value.secret);
  expect(await restarted.value.recover("owner", issued.value.credential)).toEqual({
    ok: true,
    value: issued.value.secret,
  });
  expect((await restarted.value.recover("other-owner", issued.value.credential)).ok).toBe(false);
  expect((await wrongKey.value.recover("owner", issued.value.credential)).ok).toBe(false);
  expect(await first.value.digest(issued.value.secret)).toEqual({
    ok: true,
    value: issued.value.credential.digest,
  });
  const replacement = await first.value.issue("owner");
  if (!replacement.ok) throw new Error(replacement.error.message);
  expect(replacement.value.secret).not.toBe(issued.value.secret);
  expect(
    (
      await first.value.recover("owner", {
        ...issued.value.credential,
        digest: replacement.value.credential.digest,
      })
    ).ok,
  ).toBe(false);
  expect((await first.value.digest("invalid")).ok).toBe(false);
});

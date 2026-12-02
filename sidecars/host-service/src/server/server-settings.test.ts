import { expect, it } from "bun:test";
import { serverSettingsSchema } from "./server-settings";

it("uses isolated development ports and rejects listener collisions", () => {
  const settings = serverSettingsSchema.parse({ PORT: "3100", VITE_PORT: "5174" });
  expect(settings.VITE_PORT).toBe(5174);
  expect(serverSettingsSchema.parse({}).VITE_PORT).toBe(5173);
  expect(serverSettingsSchema.safeParse({ PORT: "5174", VITE_PORT: "5174" }).success).toBe(false);
  expect(serverSettingsSchema.safeParse({ VITE_PORT: "bad" }).success).toBe(false);
  expect(
    serverSettingsSchema.safeParse({
      PORT: "3100",
      VITE_PORT: "5174",
      HUNT_OVERLAY_PORT: "5174",
      HUNT_OVERLAY_PUBLIC_ORIGIN: "http://127.0.0.1:5174",
      HUNT_OVERLAY_KEY: "51".repeat(32),
    }).success,
  ).toBe(false);
});

it("rejects settings of the removed Cloudflare Access mode instead of ignoring them", () => {
  for (const key of [
    "ACCESS_MODE",
    "CF_PUBLIC_ORIGIN",
    "CF_ACCESS_ISSUER",
    "CF_ACCESS_AUD",
    "GHOST_EMAIL",
  ]) {
    const result = serverSettingsSchema.safeParse({ [key]: "value-not-printed" });
    expect(result.success).toBe(false);
    if (!result.success) {
      expect(result.error.message).toContain(key);
      expect(result.error.message).not.toContain("value-not-printed");
    }
  }
  expect(serverSettingsSchema.parse({}).TAILNET_ACCESS).toBe("false");
});

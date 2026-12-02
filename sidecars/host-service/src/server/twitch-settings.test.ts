import { expect, it } from "bun:test";
import { parseTwitchSettings, validateTwitchOrigin } from "./twitch-settings";

const settings = {
  TWITCH_CLIENT_ID: "devapp",
  TWITCH_CLIENT_SECRET: "private-secret",
  TWITCH_REDIRECT_URI: "https://dev.example.ts.net:9443/api/twitch/callback",
  TWITCH_TOKEN_KEY: "ab".repeat(32),
};

it("disables an absent integration and rejects partial credentials and removed fixed-person IDs without disclosing values", () => {
  expect(parseTwitchSettings({})).toEqual({ ok: true, value: null });
  for (const input of [
    { TWITCH_CLIENT_SECRET: "private-secret" },
    { ...settings, TWITCH_TOKEN_KEY: "private-key" },
    { ...settings, TWITCH_GHOST_ID: "123" },
    { ...settings, TWITCH_REDIRECT_URI: "http://dev.example.ts.net:5174/api/twitch/callback" },
    {
      ...settings,
      TWITCH_REDIRECT_URI: "https://dev.example.ts.net/api/twitch/callback?secret=private-secret",
    },
  ]) {
    const parsed = parseTwitchSettings(input);
    expect(parsed.ok).toBe(false);
    expect(JSON.stringify(parsed)).not.toContain("private-secret");
    expect(JSON.stringify(parsed)).not.toContain("private-key");
  }
});

it("keeps callbacks on the local dashboard or discovered tailnet instead of arbitrary hosts", () => {
  const parsed = parseTwitchSettings(settings);
  if (!parsed.ok || !parsed.value) throw new Error("Invalid fixture");
  const network = {
    kind: "connected",
    ipv4: "100.64.0.10",
    hostnames: ["dev.example.ts.net", "100.64.0.10"],
  } as const;
  expect(validateTwitchOrigin(parsed.value, network, [3100, 5174]).ok).toBe(true);
  expect(validateTwitchOrigin(parsed.value, { kind: "disabled" }, [3100, 5174]).ok).toBe(false);
  expect(
    validateTwitchOrigin(
      { ...parsed.value, redirectUri: "http://localhost:5174/api/twitch/callback" },
      network,
      [3100, 5174],
    ).ok,
  ).toBe(true);
  expect(
    validateTwitchOrigin(
      { ...parsed.value, redirectUri: "http://localhost:5173/api/twitch/callback" },
      network,
      [3100, 5174],
    ).ok,
  ).toBe(false);
});

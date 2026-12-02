import { expect, it } from "bun:test";
import { worktreeDevelopmentEnvironment } from "./worktree-development";
import { serverSettingsSchema } from "./server-settings";
import { ledgerDevServerOptions } from "./dev-server-options";
import { LocalAccess } from "./local-access";

it("isolates a worktree launch from inherited production configuration", () => {
  const environment = worktreeDevelopmentEnvironment({
    PATH: "/usr/bin",
    HOME: "/home/test",
    DB_PATH: "/production/ledger.sqlite",
    PORT: "3000",
    CF_PUBLIC_ORIGIN: "https://production.example.com",
    ACCESS_MODE: "cloudflare",
    HUNT_OVERLAY_KEY: "production-secret",
    TWITCH_CLIENT_SECRET: "production-token",
  });
  const settings = serverSettingsSchema.parse(environment);
  expect(settings).toMatchObject({
    PORT: 3100,
    VITE_PORT: 5174,
    DB_PATH: "data/twitch-chat-dev.sqlite",
    overlay: { kind: "disabled" },
  });
  expect(environment["PATH"]).toBe("/usr/bin");
  expect(environment["CF_PUBLIC_ORIGIN"]).toBeUndefined();
  expect(environment["TWITCH_CLIENT_SECRET"]).toBeUndefined();
});

it("allows the dev phone and localhost origins without permitting arbitrary origins", () => {
  const network = {
    kind: "connected",
    ipv4: "100.64.0.10",
    hostnames: ["100.64.0.10", "dev.example.ts.net"],
  } as const;
  const options = ledgerDevServerOptions(3100, network, "data/twitch-chat-dev.sqlite", 5174);
  expect(options.port).toBe(5174);
  expect(options.strictPort).toBe(true);
  expect(options.proxy).toEqual({
    "/api": { target: "http://127.0.0.1:3100", changeOrigin: false },
  });
  const policy = LocalAccess.policy([3100, 5174], network);
  for (const hostname of ["localhost", "100.64.0.10", "dev.example.ts.net"]) {
    expect(
      LocalAccess.resolve(
        new Request(`http://${hostname}:5174/api/profiles`, {
          headers: { Origin: `http://${hostname}:5174` },
        }),
        policy,
      ).ok,
    ).toBe(true);
  }
  expect(
    LocalAccess.resolve(
      new Request("http://127.0.0.1:3100/api/profiles", {
        headers: { Origin: "http://attacker.example:5174" },
      }),
      policy,
    ).ok,
  ).toBe(false);
});

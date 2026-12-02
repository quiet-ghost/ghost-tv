import { expect, it } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ServiceLayout } from "./service-layout";
import { builtInTwitchClientId, loadRemotePort, loadServiceSettings } from "./service-settings";

it("stores the database in the layout's private state unless DB_PATH is explicit", async () => {
  const state = await mkdtemp(join(tmpdir(), "rainbet-service-settings-"));
  try {
    const layout = ServiceLayout.compiled("/$bunfs/root", state);
    const defaults = loadServiceSettings(layout, {});
    if (!defaults.ok) throw new Error(defaults.error.message);
    expect(defaults.value.server.DB_PATH).toBe(join(state, "ledger.sqlite"));
    expect(defaults.value.server.overlay.kind).toBe("disabled");
    expect(defaults.value.twitch).toBeNull();

    const explicit = loadServiceSettings(layout, { DB_PATH: ":memory:" });
    if (!explicit.ok) throw new Error(explicit.error.message);
    expect(explicit.value.server.DB_PATH).toBe(":memory:");
  } finally {
    await rm(state, { recursive: true, force: true });
  }
});

it("names the layout's overlay settings file when it cannot be parsed", async () => {
  const state = await mkdtemp(join(tmpdir(), "rainbet-service-settings-"));
  try {
    const layout = ServiceLayout.compiled("/$bunfs/root", state);
    await Bun.write(layout.overlaySettingsFile, "UNEXPECTED=1\n");
    const result = loadServiceSettings(layout, {});
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.error.message).toContain(layout.overlaySettingsFile);
  } finally {
    await rm(state, { recursive: true, force: true });
  }
});

it("reads the public Twitch client for owner sign-in and rejects malformed IDs without echoing them", () => {
  const layout = ServiceLayout.compiled("/$bunfs/root", "/tmp/ghost-stream-settings-unused");
  const configured = loadServiceSettings(layout, {
    DB_PATH: ":memory:",
    GHOST_STREAM_TWITCH_CLIENT_ID: "abc123public",
  });
  if (!configured.ok) throw new Error(configured.error.message);
  expect(configured.value.ownerSignIn).toEqual({ clientId: "abc123public" });
  const absent = loadServiceSettings(layout, { DB_PATH: ":memory:" });
  expect(absent.ok && absent.value.ownerSignIn).toBeNull();
  // An empty value turns off the compiled service's built-in client.
  const off = loadServiceSettings(layout, {
    DB_PATH: ":memory:",
    GHOST_STREAM_TWITCH_CLIENT_ID: "",
  });
  expect(off.ok && off.value.ownerSignIn).toBeNull();
  expect(/^[a-z0-9]{1,64}$/.test(builtInTwitchClientId)).toBe(true);
  const invalid = loadServiceSettings(layout, {
    DB_PATH: ":memory:",
    GHOST_STREAM_TWITCH_CLIENT_ID: "Not A Client!",
  });
  expect(invalid.ok).toBe(false);
  if (!invalid.ok) {
    expect(invalid.error.message).toContain("GHOST_STREAM_TWITCH_CLIENT_ID");
    expect(invalid.error.message).not.toContain("Not A Client!");
  }
});

it("defaults the remote listener port and rejects invalid or colliding ports", () => {
  expect(loadRemotePort({}, 3090)).toEqual({ ok: true, value: 3091 });
  expect(loadRemotePort({ GHOST_STREAM_REMOTE_PORT: "4100" }, 3090)).toEqual({
    ok: true,
    value: 4100,
  });
  for (const value of ["3090", "0", "80", "70000", "31a", ""]) {
    const parsed = loadRemotePort({ GHOST_STREAM_REMOTE_PORT: value }, 3090);
    expect(parsed.ok).toBe(false);
    if (!parsed.ok) expect(parsed.error.message).toContain("GHOST_STREAM_REMOTE_PORT");
  }
});

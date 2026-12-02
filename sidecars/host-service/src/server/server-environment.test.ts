import { expect, it } from "bun:test";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { loadServerSettings } from "./server-environment";

const base: NodeJS.ProcessEnv = { PORT: "3300" };
const saved = `HUNT_OVERLAY_PUBLIC_ORIGIN=https://overlay.example.com\nHUNT_OVERLAY_PORT=3001\nHUNT_OVERLAY_KEY=${"17".repeat(32)}\n`;

it("automatically loads saved overlay settings while preserving the existing key", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rainbet-environment-"));
  const filename = join(directory, "overlay.env");
  const environment: NodeJS.ProcessEnv = { ...base };
  try {
    await writeFile(filename, saved, { mode: 0o600 });
    const result = loadServerSettings(environment, filename);
    if (!result.ok) throw new Error(result.error.message);
    expect(result.value.PORT).toBe(3300);
    expect(result.value.overlay).toEqual({
      kind: "enabled",
      publicOrigin: "https://overlay.example.com",
      port: 3001,
      key: "17".repeat(32),
    });
    expect(environment["HUNT_OVERLAY_KEY"]).toBeUndefined();
    expect(await readFile(filename, "utf8")).toBe(saved);
    const overridden = loadServerSettings({ ...environment, HUNT_OVERLAY_PORT: "3301" }, filename);
    if (!overridden.ok) throw new Error(overridden.error.message);
    expect(overridden.value.overlay).toMatchObject({
      kind: "enabled",
      port: 3301,
      key: "17".repeat(32),
    });
  } finally {
    await rm(directory, { recursive: true });
  }
});

it("allows an absent setup file but fails closed on unreadable, empty, or unrelated saved settings", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rainbet-environment-"));
  const filename = join(directory, "overlay.env");
  try {
    const missing = loadServerSettings(base, filename);
    if (!missing.ok) throw new Error(missing.error.message);
    expect(missing.value.overlay).toEqual({ kind: "disabled" });
    expect(loadServerSettings(base, directory).ok).toBe(false);
    await writeFile(filename, "# incomplete setup\n");
    expect(loadServerSettings(base, filename).ok).toBe(false);
    await writeFile(filename, `${saved}ACCESS_MODE=local\n`);
    expect(loadServerSettings(base, filename).ok).toBe(false);
    await writeFile(filename, saved.replace("17".repeat(32), "private-invalid-value"));
    const invalid = loadServerSettings(base, filename);
    expect(invalid.ok).toBe(false);
    expect(JSON.stringify(invalid)).not.toContain("private-invalid-value");
  } finally {
    await rm(directory, { recursive: true });
  }
});
